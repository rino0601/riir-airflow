//! Reads for core options without aliases, team overrides or secret sources.
//! Bootstrap owns the live ConfigParser and its defaults. Read both in place
//! so conf.set/remove_option and os.environ changes take effect immediately.
use pyo3::{exceptions::PyValueError, prelude::*, types::PyDict};

fn config_error(py: Python<'_>, message: String) -> PyResult<PyErr> {
    Ok(PyErr::from_value(
        py.import("airflow.exceptions")?
            .getattr("AirflowConfigException")?
            .call1((message,))?,
    ))
}

fn expand(mut value: Bound<'_, PyAny>) -> PyResult<Bound<'_, PyAny>> {
    let path = value.py().import("os.path")?;
    loop {
        let next =
            path.call_method1("expanduser", (path.call_method1("expandvars", (&value,))?,))?;
        if next.eq(&value)? {
            return Ok(value);
        }
        value = next;
    }
}

fn core<'py>(py: Python<'py>, key: &str, fallback: Option<&str>) -> PyResult<Bound<'py, PyAny>> {
    let key = key.to_ascii_lowercase();
    let key = key.as_str();
    let name = format!("AIRFLOW__CORE__{}", key.to_uppercase());
    let env = py
        .import("os")?
        .getattr("environ")?
        .call_method1("get", (name,))?;
    if !env.is_none() {
        return expand(env);
    }

    let conf = py.import("airflow.configuration")?.getattr("conf")?;
    // Invoke the stdlib descriptor directly to read only the configured layer.
    let parser = py.import("configparser")?.getattr("ConfigParser")?;
    let options = PyDict::new(py);
    options.set_item("fallback", py.None())?;
    let configured = parser.call_method("get", (&conf, "core", key), Some(&options))?;
    if !configured.is_none() {
        return expand(configured);
    }
    for source in [
        "_default_values",
        "_provider_metadata_config_fallback_default_values",
        "_provider_cfg_config_fallback_default_values",
    ] {
        if source != "_default_values"
            && !conf.getattr("_use_providers_configuration")?.is_truthy()?
        {
            break;
        }
        let value = conf
            .getattr(source)?
            .call_method("get", ("core", key), Some(&options))?;
        if !value.is_none() {
            return expand(value);
        }
    }
    if let Some(value) = fallback {
        return expand(value.into_pyobject(py)?.into_any());
    }
    Err(config_error(
        py,
        format!("section/key [core/{key}] not found in config"),
    )?)
}

pub(super) fn ignore_syntax(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    core(py, "dag_ignore_file_syntax", Some("glob"))
}

fn boolean(py: Python<'_>, key: &str) -> PyResult<bool> {
    let value = core(py, key, None)?.extract::<String>()?;
    let normalized = value
        .split('#')
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    match normalized.as_str() {
        "t" | "true" | "1" => Ok(true),
        "f" | "false" | "0" => Ok(false),
        _ => Err(config_error(
            py,
            format!(
                r#"Failed to convert value to bool. Please check "{key}" key in "core" section. Current value: "{normalized}"."#
            ),
        )?),
    }
}

pub(super) fn load_examples(py: Python<'_>) -> PyResult<bool> {
    boolean(py, "LOAD_EXAMPLES")
}

pub(super) fn multi_team(py: Python<'_>) -> PyResult<bool> {
    boolean(py, "multi_team")
}

pub(super) fn dagbag_import_timeout(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let value = core(py, "dagbag_import_timeout", None)?;
    match py.import("builtins")?.getattr("float")?.call1((&value,)) {
        Err(err) if err.is_instance_of::<PyValueError>(py) => Err(config_error(
            py,
            format!(
                r#"Failed to convert value to float. Please check "DAGBAG_IMPORT_TIMEOUT" key in "core" section. Current value: "{value}"."#
            ),
        )?),
        result => result,
    }
}

pub(super) fn parallelism(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let value = core(py, "parallelism", None)?;
    let builtins = py.import("builtins")?;
    let integer = builtins.getattr("int")?;
    match integer.call1((&value,)) {
        Err(err) if err.is_instance_of::<PyValueError>(py) => (),
        result => return result,
    }
    // Airflow accepts an integral floating-point representation, including
    // scientific notation. Keep Python's arbitrary precision integer result.
    match builtins.getattr("float")?.call1((&value,)) {
        Ok(number) if number.call_method0("is_integer")?.is_truthy()? => integer.call1((number,)),
        Err(err) if !err.is_instance_of::<PyValueError>(py) => Err(err),
        _ => Err(config_error(
            py,
            format!(
                r#"Failed to convert value to int. Please check "PARALLELISM" key in "core" section. Current value: "{value}"."#
            ),
        )?),
    }
}
