pub(crate) mod api_fastapi;
pub(crate) mod async_support;
pub(crate) mod configuration;
pub(crate) mod datamodels;
pub(crate) mod decorators;
pub(crate) mod exceptions;
pub(crate) mod executors;
pub(crate) mod hooks;
pub(crate) mod lineage;
pub(crate) mod listeners;
pub(crate) mod plugins_manager;
pub(crate) mod policies;
pub(crate) mod sdk;
pub(crate) mod secrets;
pub(crate) mod timetables;
pub(crate) mod triggers;
pub(crate) mod utils;
pub(crate) use registration::airflow_module_replacements;

mod schema {
    use pyo3::{exceptions::PyValueError, prelude::*};
    use serde_json::Value;

    // Python's JSON encoder accepts non-finite floats. Represent them only in the
    // validation copy by non-integral decimals longer than any float repr. Neither
    // Python integers nor finite floats can produce these tokens via json.dumps.
    const NAN_PREFIX: &str = "0.100000000000000000000000000001";
    const INF: &str = "0.100000000000000000000000000002";
    const NEG_INF: &str = "-0.100000000000000000000000000002";

    // A single conversion spans both Param schema and instance. Python's
    // container equality recognizes repeated references to the same NaN.
    #[derive(Default)]
    struct Conversion {
        nan_ids: std::collections::HashMap<usize, usize>,
        nonfinite: bool,
    }

    impl Conversion {
        fn json(&mut self, value: &Bound<'_, PyAny>) -> PyResult<Value> {
            use pyo3::types::{PyDict, PyList, PyString, PyTuple};
            let dumps = value.py().import("json")?.getattr("dumps")?;
            let encoded = dumps.call1((value,))?;
            let text: &str = encoded.extract()?;
            let err = match serde_json::from_str(text) {
                Ok(v) => return Ok(v),
                Err(err) => err,
            };
            // Walk only containers rejected by serde_json. This keeps object
            // identity available without interpreting strings as numeric tokens.
            if let Ok(dict) = value.cast::<PyDict>() {
                let mut result = serde_json::Map::new();
                for (key, item) in dict.iter() {
                    let name = if key.is_instance_of::<PyString>() {
                        key.extract::<String>()?
                    } else {
                        dumps.call1((key,))?.extract::<String>()?
                    };
                    result.insert(name, self.json(&item)?);
                }
                return Ok(Value::Object(result));
            }
            if value.is_instance_of::<PyList>() || value.is_instance_of::<PyTuple>() {
                return value
                    .try_iter()?
                    .map(|item| self.json(&item?))
                    .collect::<PyResult<_>>()
                    .map(Value::Array);
            }
            let token = match text {
                "NaN" => {
                    let next = self.nan_ids.len();
                    let id = self.nan_ids.entry(value.as_ptr() as usize).or_insert(next);
                    format!("{NAN_PREFIX}{id}1")
                }
                "Infinity" => INF.to_owned(),
                "-Infinity" => NEG_INF.to_owned(),
                _ => return Err(PyValueError::new_err(err.to_string())),
            };
            self.nonfinite = true;
            serde_json::from_str(&token).map_err(|err| PyValueError::new_err(err.to_string()))
        }
    }

    // Only the ordering relative to infinities matters here. The crate handles
    // comparisons between finite numbers at their original precision.
    fn nonfinite_number(value: &Value) -> Option<f64> {
        match value.as_number()?.as_str() {
            text if text.starts_with(NAN_PREFIX) => Some(f64::NAN),
            INF => Some(f64::INFINITY),
            NEG_INF => Some(f64::NEG_INFINITY),
            _ => None,
        }
    }

    struct NumericRule {
        limit: Option<f64>,
        keyword: &'static str,
        finite: jsonschema::Validator,
    }

    impl<'i> jsonschema::Keyword<'i> for NumericRule {
        fn is_valid(&self, instance: &'i Value) -> bool {
            if !instance.is_number() {
                return true;
            }
            let number = nonfinite_number(instance);
            if number.is_none() && self.limit.is_none() {
                return self.finite.is_valid(instance);
            }
            if self.keyword == "multipleOf" {
                return number.is_none() && self.limit == Some(f64::INFINITY);
            }
            use std::cmp::Ordering::{Equal, Greater, Less};
            let order = number
                .unwrap_or_default()
                .partial_cmp(&self.limit.unwrap_or_default());
            // Unordered comparisons with NaN do not violate Python bounds.
            match self.keyword {
                "minimum" => order != Some(Less),
                "maximum" => order != Some(Greater),
                "exclusiveMinimum" => !matches!(order, Some(Less | Equal)),
                "exclusiveMaximum" => !matches!(order, Some(Greater | Equal)),
                _ => unreachable!(),
            }
        }

        fn validate(&self, instance: &'i Value) -> Result<(), jsonschema::ValidationError<'i>> {
            if self.is_valid(instance) {
                Ok(())
            } else {
                Err(jsonschema::ValidationError::custom(format!(
                    "failed {}",
                    self.keyword
                )))
            }
        }
    }

    pub(super) fn provider_validator(schema: &Bound<'_, PyAny>) -> PyResult<jsonschema::Validator> {
        compile(schema, false, &mut Conversion::default())
    }

    fn compile(
        schema: &Bound<'_, PyAny>,
        formats: bool,
        conversion: &mut Conversion,
    ) -> PyResult<jsonschema::Validator> {
        let schema = conversion
            .json(schema)
            .map_err(|err| PyValueError::new_err(format!("Invalid JSON schema: {err}")))?;
        let mut options = jsonschema::options().should_validate_formats(formats);
        if conversion.nonfinite {
            let draft = jsonschema::Draft::default().detect(&schema);
            for keyword in [
                "minimum",
                "maximum",
                "exclusiveMinimum",
                "exclusiveMaximum",
                "multipleOf",
            ] {
                if draft == jsonschema::Draft::Draft4 && keyword.starts_with("exclusive") {
                    continue;
                }
                options = options.with_keyword(keyword, move |parent, limit, _| {
                    // Draft 4 expresses exclusivity as a boolean sibling.
                    let keyword = if draft == jsonschema::Draft::Draft4 {
                        match keyword {
                            "minimum"
                                if parent.get("exclusiveMinimum") == Some(&Value::Bool(true)) =>
                            {
                                "exclusiveMinimum"
                            }
                            "maximum"
                                if parent.get("exclusiveMaximum") == Some(&Value::Bool(true)) =>
                            {
                                "exclusiveMaximum"
                            }
                            _ => keyword,
                        }
                    } else {
                        keyword
                    };
                    let finite =
                        jsonschema::draft202012::new(&serde_json::json!({(keyword): limit}))?;
                    Ok(Box::new(NumericRule {
                        keyword,
                        finite,
                        limit: nonfinite_number(limit),
                    }))
                });
            }
        }
        if formats {
            // Param uses the same format checker for all schema drafts.
            let draft = jsonschema::Draft::default().detect(&schema);
            for name in ["uuid", "duration", "idn-hostname"] {
                if !options.is_known_format(draft, name) {
                    let checker = jsonschema::draft202012::options()
                        .should_validate_formats(true)
                        .build(&serde_json::json!({"format": name}))
                        .map_err(|err| PyValueError::new_err(err.to_string()))?;
                    options = options.with_format(name, move |s| checker.is_valid(&Value::from(s)));
                }
            }
            // Optional checkers absent in Airflow's environment remain annotations.
            for name in [
                "date-time",
                "hostname",
                "iri",
                "iri-reference",
                "json-pointer",
                "relative-json-pointer",
                "uri",
                "uri-reference",
                "uri-template",
            ] {
                options = options.with_format(name, |_| true);
            }
            for name in ["email", "idn-email"] {
                options = options.with_format(name, |s| s.contains('@'));
            }
            options = options
                .with_format("time", |s| {
                    Python::attach(|py| {
                        py.import("datetime")
                            .and_then(|m| {
                                m.getattr("datetime")?
                                    .call_method1("strptime", (s, "%H:%M:%S"))
                            })
                            .is_ok()
                    })
                })
                .with_format("regex", |s| {
                    Python::attach(|py| {
                        py.import("re")
                            .and_then(|m| m.call_method1("compile", (s,)))
                            .is_ok()
                    })
                });
        }
        options
            .build(&schema)
            .map_err(|err| PyValueError::new_err(format!("Invalid JSON schema: {err}")))
    }

    pub(super) fn param_violation(
        schema: &Bound<'_, PyAny>,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<Option<String>> {
        let mut conversion = Conversion::default();
        let instance = conversion.json(value)?;
        let validator = compile(schema, true, &mut conversion)?;
        Ok(violation(&validator, &instance))
    }

    pub(super) fn provider_violation(
        validator: &jsonschema::Validator,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<Option<String>> {
        Ok(violation(validator, &Conversion::default().json(value)?))
    }

    fn violation(validator: &jsonschema::Validator, instance: &Value) -> Option<String> {
        validator.validate(instance).err().map(|err| {
            format!(
                "{err} (schema {}, instance {})",
                err.schema_path(),
                err.instance_path()
            )
        })
    }
}

pub(crate) mod providers_discovery {
    use pyo3::{
        exceptions::{PyException, PyValueError},
        prelude::*,
        types::PyDict,
    };

    pub(super) fn register(modules: &Bound<'_, PyDict>, loaded: &Bound<'_, PyAny>) -> PyResult<()> {
        for path in [
            "airflow._shared.providers_discovery",
            "airflow.sdk._shared.providers_discovery",
        ] {
            if loaded.contains(path)? {
                continue;
            }
            let module = PyModule::new(modules.py(), path)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            module.add_function(wrap_pyfunction!(
                discover_all_providers_from_packages,
                &module
            )?)?;
            modules.set_item(path, module)?;
        }
        Ok(())
    }

    #[pyfunction]
    fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
        // Each manager needs the types and cache decorator from its own package.
        let child = module
            .py()
            .import(format!("{}.providers_discovery", module.name()?))?;
        for name in [
            "KNOWN_UNHANDLED_OPTIONAL_FEATURE_ERRORS",
            "HookClassProvider",
            "HookInfo",
            "LazyDictWithCache",
            "PluginInfo",
            "ProviderInfo",
            "_check_builtin_provider_prefix",
            "_create_provider_info_schema_validator",
            "log_import_warning",
            "log_optional_feature_disabled",
            "provider_info_cache",
        ] {
            module.add(name, child.getattr(name)?)?;
        }
        Ok(())
    }

    fn documentation_url(metadata: &Bound<'_, PyAny>) -> PyResult<Option<String>> {
        let urls = metadata.call_method1("get_all", ("Project-URL",))?;
        if !urls.is_none() {
            for entry in urls.try_iter()? {
                let value = entry?.extract::<String>()?;
                if let Some((key, url)) = value.split_once(',')
                    && key.trim().eq_ignore_ascii_case("documentation")
                {
                    return Ok(Some(url.trim().to_owned()));
                }
            }
        }
        Ok(None)
    }

    // PEP 503 collapses each run of distribution name separators to one hyphen.
    fn normalize_distribution_name(name: &str) -> String {
        let mut normalized = String::with_capacity(name.len());
        for ch in name.chars() {
            if matches!(ch, '-' | '_' | '.') {
                if !normalized.ends_with('-') {
                    normalized.push('-');
                }
            } else {
                normalized.push(ch.to_ascii_lowercase());
            }
        }
        normalized
    }

    #[pyfunction(pass_module, signature=(provider_dict, provider_schema_validator, incompatibility_reason=None))]
    fn discover_all_providers_from_packages(
        module: &Bound<'_, PyModule>,
        provider_dict: &Bound<'_, PyDict>,
        provider_schema_validator: &Bound<'_, PyAny>,
        incompatibility_reason: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        let py = module.py();
        let log = py
            .import("logging")?
            .call_method1("getLogger", (module.name()?,))?;
        // Read only the installed schema from the manager's validator.
        let validator =
            super::schema::provider_validator(&provider_schema_validator.getattr("schema")?)?;
        let filter = PyDict::new(py);
        filter.set_item("group", "apache_airflow_provider")?;
        // Keep distribution order, including duplicate installations on sys.path.
        let distributions = py
            .import("importlib.metadata")?
            .call_method0("distributions")?;
        for dist in distributions.try_iter()? {
            let dist = dist?;
            let entries = match dist
                .getattr("entry_points")
                .and_then(|eps| eps.call_method("select", (), Some(&filter)))
            {
                Ok(entries) => entries,
                Err(err) if err.is_instance_of::<PyException>(py) => {
                    log.call_method1(
                        "warning",
                        (
                            "Skipping unreadable entry points for %s: %s",
                            &dist,
                            err.value(py),
                        ),
                    )?;
                    continue;
                }
                Err(err) => return Err(err),
            };
            for entry in entries.try_iter()? {
                let entry = entry?;
                let metadata = dist.getattr("metadata")?;
                if !metadata.is_truthy()? {
                    continue;
                }
                let name = normalize_distribution_name(metadata.get_item("name")?.extract()?);
                if provider_dict.contains(&name)? {
                    continue;
                }
                let version = dist.getattr("version")?;
                if let Some(check) = incompatibility_reason {
                    let reason = check.call1((&dist,))?;
                    if reason.is_truthy()? {
                        log.call_method1("warning", (reason,))?;
                        continue;
                    }
                }
                let info = entry.call_method0("load")?.call0()?;
                let violation = match super::schema::provider_violation(&validator, &info) {
                    Ok(result) => result,
                    Err(err)
                        if err.is_instance_of::<pyo3::exceptions::PyTypeError>(py)
                            || err.is_instance_of::<PyValueError>(py) =>
                    {
                        Some(err.to_string())
                    }
                    Err(err) => return Err(err),
                };
                if let Some(err) = violation {
                    log.call_method1(
                        "warning",
                        ("Skipping provider %s with invalid metadata: %s", &name, err),
                    )?;
                    continue;
                }
                let declared = info.call_method1("get", ("package-name",))?;
                if !declared.is_truthy()? {
                    log.call_method1(
                        "warning",
                        ("Skipping provider %s without package-name", &name),
                    )?;
                    continue;
                }
                if !declared.eq(&name)? {
                    return Err(PyValueError::new_err(format!(
                        "The package '{name}' from packaging information {declared} do not match. Please make sure they are aligned"
                    )));
                }
                info.set_item("documentation-url", documentation_url(&metadata)?)?;
                // Loading an external provider can itself trigger registration.
                if !provider_dict.contains(&name)? {
                    provider_dict.set_item(
                        name,
                        module.getattr("ProviderInfo")?.call1((version, info))?,
                    )?;
                }
            }
        }
        Ok(())
    }
}

mod registration {
    use super::api_fastapi::auth::managers::base_auth_manager;
    use super::exceptions as core_exceptions;
    use super::executors::base_executor;
    use super::hooks::base as hooks;
    use super::lineage as core_lineage;
    use super::listeners::listener;
    use super::plugins_manager;
    use super::policies;
    use super::sdk::bases::branch;
    use super::sdk::bases::decorator;
    use super::sdk::bases::notifier;
    use super::sdk::bases::operator;
    use super::sdk::bases::operatorlink;
    use super::sdk::bases::resumablejobmixin;
    use super::sdk::bases::sensor;
    use super::sdk::bases::skipmixin;
    use super::sdk::bases::timetable;
    use super::sdk::bases::xcom;
    use super::sdk::definitions::asset;
    use super::sdk::definitions::connection;
    use super::sdk::definitions::context;
    use super::sdk::definitions::deadline;
    use super::sdk::definitions::decorators;
    use super::sdk::definitions::edges;
    use super::sdk::definitions::mappedoperator;
    use super::sdk::definitions::param;
    use super::sdk::definitions::partition_mappers::base as partition_mapper;
    use super::sdk::definitions::partition_mappers::chain as chain_mapper;
    use super::sdk::definitions::partition_mappers::identity as identity_mapper;
    use super::sdk::definitions::partition_mappers::wait_policy;
    use super::sdk::definitions::partition_mappers::window;
    use super::sdk::definitions::retry_policy;
    use super::sdk::definitions::taskgroup;
    use super::sdk::definitions::variable;
    use super::sdk::definitions::xcom_arg;
    use super::sdk::exceptions as sdk_exceptions;
    use super::sdk::execution_time::context as execution_context;
    use super::sdk::execution_time::xcom as xcom_backend;
    use super::sdk::io::path as io_path;
    use super::sdk::lineage;
    use super::sdk::types as sdk_types;
    use super::sdk::{definitions::dag, importers};
    use super::secrets::base_secrets;
    use super::triggers::base as triggers;
    use super::utils::state;
    use super::{
        decorators as legacy,
        sdk::{bases::hook, definitions::timetables},
        timetables::base as core_timetable,
    };
    use pyo3::{prelude::*, types::PyDict};
    #[pyfunction]
    pub(crate) fn airflow_module_replacements(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
        let modules = PyDict::new(py);
        let loaded_modules = py.import("sys")?.getattr("modules")?;
        importers::register_group(&modules, &loaded_modules)?;
        super::configuration::register(&modules, &loaded_modules)?;
        super::providers_discovery::register(&modules, &loaded_modules)?;
        // Already-loaded providers may inherit the upstream executor base class.
        if !loaded_modules.contains(base_executor::MODULE_PATH)? {
            modules.set_item(base_executor::MODULE_PATH, base_executor::module(py)?)?;
        }
        // Airflow binds its public alias and backend subclasses during its import.
        // Keep that class hierarchy intact if Airflow was loaded before activation.
        if !loaded_modules.contains(base_secrets::MODULE_PATH)? {
            modules.set_item(base_secrets::MODULE_PATH, base_secrets::module(py)?)?;
        }
        modules.set_item(plugins_manager::MODULE_PATH, plugins_manager::module(py)?)?;
        modules.set_item(policies::MODULE_PATH, policies::module(py)?)?;
        modules.set_item(retry_policy::MODULE_PATH, retry_policy::module(py)?)?;
        // An already-imported DAG captures DeadlineAlert in its attrs validator.
        if !loaded_modules.contains(dag::MODULE_PATH)? {
            modules.set_item(dag::MODULE_PATH, dag::module(py)?)?;
            modules.set_item(deadline::MODULE_PATH, deadline::module(py)?)?;
        }
        // BaseOperator and the legacy Label alias bind these objects at import time.
        if !loaded_modules.contains(edges::MODULE_PATH)? {
            modules.set_item(edges::MODULE_PATH, edges::module(py)?)?;
        }
        modules.set_item(context::MODULE_PATH, context::module(py)?)?;
        modules.set_item(
            execution_context::MODULE_PATH,
            execution_context::module(py)?,
        )?;
        modules.set_item(hooks::MODULE_PATH, hooks::module(py)?)?;
        // Preserve the base class already held by imported provider subclasses.
        if !loaded_modules.contains(hook::MODULE_PATH)? {
            modules.set_item(hook::MODULE_PATH, hook::module(py)?)?;
        }
        // Provider subclasses and the SDK alias may already hold the upstream base.
        if !loaded_modules.contains(notifier::MODULE_PATH)? {
            modules.set_item(notifier::MODULE_PATH, notifier::module(py)?)?;
        }
        modules.set_item(operatorlink::MODULE_PATH, operatorlink::module(py)?)?;
        modules.set_item(state::MODULE_PATH, state::module(py)?)?;
        // DAG and already-created SDK timetables may hold the upstream base class.
        if !loaded_modules.contains(timetable::MODULE_PATH)? {
            modules.set_item(timetable::MODULE_PATH, timetable::module(py)?)?;
        }
        // The timetable encoder registers SDK interval types by identity.
        if !loaded_modules.contains(timetables::interval::MODULE_PATH)? {
            modules.set_item(
                timetables::interval::MODULE_PATH,
                timetables::interval::module(py)?,
            )?;
        }
        // Preserve SDK trigger identities if the DAG or timetable encoder has loaded them.
        if !loaded_modules.contains(timetables::trigger::MODULE_PATH)? {
            modules.set_item(
                timetables::trigger::MODULE_PATH,
                timetables::trigger::module(py)?,
            )?;
        }
        // Keep SDK timetable identities already registered with the serializer.
        if !loaded_modules.contains(timetables::assets::MODULE_PATH)? {
            modules.set_item(
                timetables::assets::MODULE_PATH,
                timetables::assets::module(py)?,
            )?;
        }
        modules.set_item(core_timetable::MODULE_PATH, core_timetable::module(py)?)?;
        // A preloaded mapper binds its policy factory, and Airflow's serializer
        // registers concrete mapper, policy and window classes by identity.
        if !loaded_modules.contains(partition_mapper::MODULE_PATH)? {
            modules.set_item(wait_policy::MODULE_PATH, wait_policy::module(py)?)?;
            modules.set_item(window::MODULE_PATH, window::module(py)?)?;
            modules.set_item(partition_mapper::MODULE_PATH, partition_mapper::module(py)?)?;
        }
        // Preserve the concrete class if an SDK caller or serializer already loaded it.
        if !loaded_modules.contains(identity_mapper::MODULE_PATH)? {
            modules.set_item(identity_mapper::MODULE_PATH, identity_mapper::module(py)?)?;
        }
        if !loaded_modules.contains(chain_mapper::MODULE_PATH)? {
            modules.set_item(chain_mapper::MODULE_PATH, chain_mapper::module(py)?)?;
        }
        // Imported providers and serializers may already hold these classes.
        if !loaded_modules.contains(triggers::MODULE_PATH)? {
            modules.set_item(triggers::MODULE_PATH, triggers::module(py)?)?;
        }
        // Keep Connection aliases coherent if a provider imported the class before activation.
        if !loaded_modules.contains(connection::MODULE_PATH)? {
            modules.set_item(connection::MODULE_PATH, connection::module(py)?)?;
        }
        // A provider may already hold the upstream Variable type.
        if !loaded_modules.contains(variable::MODULE_PATH)? {
            modules.set_item(variable::MODULE_PATH, variable::module(py)?)?;
        }
        // A configured backend may already subclass the upstream base.
        if !loaded_modules.contains(xcom::MODULE_PATH)? {
            modules.set_item(xcom::MODULE_PATH, xcom::module(py)?)?;
        }
        // Keep the SDK and provider aliases coherent when callers already hold these types.
        if !loaded_modules.contains(sdk_types::MODULE_PATH)? {
            modules.set_item(sdk_types::MODULE_PATH, sdk_types::module(py)?)?;
        }
        if !loaded_modules.contains(xcom_backend::MODULE_PATH)? {
            modules.set_item(xcom_backend::MODULE_PATH, xcom_backend::module(py)?)?;
        }
        // Keep the existing singleton and its listeners when core already imported it.
        if !loaded_modules.contains(listener::MODULE_PATH)? {
            modules.set_item(listener::MODULE_PATH, listener::module(py)?)?;
        }
        // DAGs, serializers, and providers can already hold the original classes.
        if !loaded_modules.contains(asset::MODULE_PATH)? {
            modules.set_item(asset::MODULE_PATH, asset::module(py)?)?;
        }
        if !loaded_modules.contains(asset::decorators::MODULE_PATH)? {
            modules.set_item(
                asset::decorators::MODULE_PATH,
                asset::decorators::module(py)?,
            )?;
        }
        // An already-loaded branching operator can hold the upstream mixin as a base.
        if !loaded_modules.contains(resumablejobmixin::MODULE_PATH)? {
            modules.set_item(
                resumablejobmixin::MODULE_PATH,
                resumablejobmixin::module(py)?,
            )?;
        }
        if !loaded_modules.contains(branch::MODULE_PATH)? {
            modules.set_item(branch::MODULE_PATH, branch::module(py)?)?;
        }
        if !loaded_modules.contains(sensor::MODULE_PATH)? {
            modules.set_item(sensor::MODULE_PATH, sensor::module(py)?)?;
        }
        if !loaded_modules.contains(skipmixin::MODULE_PATH)? {
            modules.set_item(skipmixin::MODULE_PATH, skipmixin::module(py)?)?;
        }
        // Preserve types already bound by SDK consumers and the core exception aliases.
        if !loaded_modules.contains(sdk_exceptions::MODULE_PATH)? {
            modules.set_item(sdk_exceptions::MODULE_PATH, sdk_exceptions::module(py)?)?;
        }
        // Core and providers may already have caught or bound the original classes.
        if !loaded_modules.contains(core_exceptions::MODULE_PATH)? {
            modules.set_item(core_exceptions::MODULE_PATH, core_exceptions::module(py)?)?;
        }
        // Lineage contexts and providers may already hold the upstream path class.
        if !loaded_modules.contains(io_path::MODULE_PATH)? {
            modules.set_item(io_path::MODULE_PATH, io_path::module(py)?)?;
        }
        // Provider aliases and readers may already hold the upstream collector or its singleton.
        if !loaded_modules.contains(lineage::MODULE_PATH)? {
            modules.set_item(lineage::MODULE_PATH, lineage::module(py)?)?;
        }
        if !loaded_modules.contains(core_lineage::MODULE_PATH)? {
            modules.set_item(core_lineage::MODULE_PATH, core_lineage::module(py)?)?;
        }
        // Preserve the class identities already held by DAGs and serializers.
        if !loaded_modules.contains(param::MODULE_PATH)? {
            modules.set_item(param::MODULE_PATH, param::module(py)?)?;
        }
        if !loaded_modules.contains(base_auth_manager::MODULE_PATH)? {
            modules.set_item(
                base_auth_manager::MODULE_PATH,
                base_auth_manager::module(py)?,
            )?;
        }
        if !loaded_modules.contains(decorators::setup_teardown::CONTEXT_PATH)? {
            modules.set_item(
                decorators::setup_teardown::CONTEXT_PATH,
                decorators::setup_teardown::context_module(py)?,
            )?;
        }
        // Already imported SDK consumers may hold the upstream XComArg types.
        if !loaded_modules.contains(xcom_arg::MODULE_PATH)? {
            modules.set_item(xcom_arg::MODULE_PATH, xcom_arg::module(py)?)?;
        }
        // Providers may already inherit the original class. Keep that hierarchy intact.
        if !loaded_modules.contains(operator::MODULE_PATH)? {
            modules.set_item(operator::MODULE_PATH, operator::module(py)?)?;
        }
        if !loaded_modules.contains(mappedoperator::MODULE_PATH)? {
            modules.set_item(mappedoperator::MODULE_PATH, mappedoperator::module(py)?)?;
        }
        if !loaded_modules.contains(decorator::MODULE_PATH)? {
            modules.set_item(decorator::MODULE_PATH, decorator::module(py)?)?;
        }
        // Keep any group classes already captured by DAGs and provider factories.
        if !loaded_modules.contains(taskgroup::MODULE_PATH)? {
            modules.set_item(taskgroup::MODULE_PATH, taskgroup::module(py)?)?;
        }
        legacy::register(&modules)?;
        if !loaded_modules.contains(decorators::MODULE_PATH)? {
            modules.set_item(
                decorators::condition::MODULE_PATH,
                decorators::condition::module(py)?,
            )?;
            modules.set_item(
                decorators::setup_teardown::MODULE_PATH,
                decorators::setup_teardown::module(py)?,
            )?;
            modules.set_item(
                decorators::task_group::MODULE_PATH,
                decorators::task_group::module(py)?,
            )?;
            modules.set_item(decorators::MODULE_PATH, decorators::module(py)?)?;
        }
        Ok(modules)
    }
}
