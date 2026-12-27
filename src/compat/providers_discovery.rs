use crate::providers_discovery::{self, PackageNameError, normalize_distribution_name};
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
    if urls.is_none() {
        return Ok(None);
    }
    providers_discovery::documentation_url(urls.try_iter()?.map(|entry| entry?.extract()))
}

#[pyfunction(pass_module, signature=(provider_dict, provider_schema_validator, incompatibility_reason=None))]
fn discover_all_providers_from_packages(
    module: &Bound<'_, PyModule>,
    provider_dict: &Bound<'_, PyDict>,
    provider_schema_validator: &Bound<'_, PyAny>,
    incompatibility_reason: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let validator =
        super::schema::provider_validator(&provider_schema_validator.getattr("schema")?)?;
    discover(
        module.py(),
        &validator,
        incompatibility_reason,
        Target::Manager {
            module,
            provider_dict,
        },
    )
}

type Metadata = std::collections::BTreeMap<String, serde_json::Value>;

#[pyfunction]
pub(super) fn incompatibility_reason(dist: &Bound<'_, PyAny>) -> PyResult<Option<String>> {
    let name = normalize_distribution_name(dist.getattr("metadata")?.get_item("Name")?.extract()?);
    providers_discovery::incompatibility_reason(
        &name,
        || dist.getattr("version")?.extract(),
        || {
            dist.call_method1("read_text", ("direct_url.json",))?
                .extract()
        },
        PyValueError::new_err,
    )
}

pub(super) fn runtime_metadata(
    py: Python<'_>,
    validator: &crate::schema::Validator,
    check: Option<&Bound<'_, PyAny>>,
) -> PyResult<Metadata> {
    let mut providers = Metadata::new();
    discover(py, validator, check, Target::Runtime(&mut providers))?;
    Ok(providers)
}

enum Target<'a, 'py> {
    Manager {
        module: &'a Bound<'py, PyModule>,
        provider_dict: &'a Bound<'py, PyDict>,
    },
    Runtime(&'a mut Metadata),
}

fn discover(
    py: Python<'_>,
    validator: &crate::schema::Validator,
    incompatibility_reason: Option<&Bound<'_, PyAny>>,
    mut target: Target<'_, '_>,
) -> PyResult<()> {
    let log = py
        .import("logging")?
        .call_method1("getLogger", ("airflow.providers_discovery",))?;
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
            if match &target {
                Target::Manager { provider_dict, .. } => provider_dict.contains(&name)?,
                Target::Runtime(providers) => providers.contains_key(&name),
            } {
                continue;
            }

            if let Some(check) = incompatibility_reason {
                let reason = check.call1((&dist,))?;
                if reason.is_truthy()? {
                    log.call_method1("warning", (reason,))?;
                    continue;
                }
            }
            let info = entry.call_method0("load")?.call0()?;
            let data = match super::schema::provider_metadata(validator, &info) {
                Ok(result) => result,
                Err(err)
                    if err.is_instance_of::<pyo3::exceptions::PyTypeError>(py)
                        || err.is_instance_of::<PyValueError>(py) =>
                {
                    Err(err.to_string())
                }
                Err(err) => return Err(err),
            };
            let data = match data {
                Ok(data) => data,
                Err(err) => {
                    log.call_method1(
                        "warning",
                        ("Skipping provider %s with invalid metadata: %s", &name, err),
                    )?;
                    continue;
                }
            };
            let declared = info.call_method1("get", ("package-name",))?;
            match providers_discovery::validate_package_name(&name, declared.extract()?) {
                Ok(()) => {}
                Err(PackageNameError::Missing) => {
                    log.call_method1(
                        "warning",
                        ("Skipping provider %s without package-name", &name),
                    )?;
                    continue;
                }
                Err(PackageNameError::Mismatch) => {
                    return Err(PyValueError::new_err(format!(
                        "The package '{name}' from packaging information {declared} do not match. Please make sure they are aligned"
                    )));
                }
            }
            match &mut target {
                Target::Runtime(providers) => {
                    providers.insert(name, data);
                }
                Target::Manager {
                    module,
                    provider_dict,
                } => {
                    info.set_item("documentation-url", documentation_url(&metadata)?)?;
                    // Loading an external provider can itself trigger registration.
                    if !provider_dict.contains(&name)? {
                        let record = module
                            .getattr("ProviderInfo")?
                            .call1((dist.getattr("version")?, info))?;
                        provider_dict.set_item(name, record)?;
                    }
                }
            }
        }
    }
    Ok(())
}
