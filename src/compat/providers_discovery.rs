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
