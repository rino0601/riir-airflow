//! SDK configuration is lazy and has its own file, defaults and backend cache.
use super::super::configuration as config;
use pyo3::{
    exceptions::{PyAttributeError, PyIndexError, PyKeyError, PyValueError},
    prelude::*,
    types::{PyDict, PyList, PyTuple},
};

const MODULE: &str = "airflow.sdk.configuration";

pub(crate) fn register(modules: &Bound<'_, PyDict>, loaded: &Bound<'_, PyAny>) -> PyResult<()> {
    if loaded.contains(MODULE)? {
        return Ok(());
    }
    let py = modules.py();
    // Keep importing the exception independent of the upstream parser initializer.
    let shared = "airflow.sdk._shared.configuration";
    if !loaded.contains(shared)? {
        let package = PyModule::new(py, shared)?;
        package.add_function(wrap_pyfunction!(_riir_exec_module, &package)?)?;
        modules.set_item(shared, package)?;
    }
    let exceptions = "airflow.sdk._shared.configuration.exceptions";
    if !loaded.contains(exceptions)? {
        let m = PyModule::new(py, exceptions)?;
        m.add(
            "AirflowConfigException",
            PyErr::new_type(
                py,
                c"airflow.sdk._shared.configuration.exceptions.AirflowConfigException",
                None,
                None,
                None,
            )?,
        )?;
        modules.set_item(exceptions, m)?;
    }
    let m = PyModule::new(py, MODULE)?;
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
    modules.set_item(MODULE, m)
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add(
        "AirflowConfigException",
        py.import("airflow.sdk._shared.configuration.exceptions")?
            .getattr("AirflowConfigException")?,
    )?;
    if m.name()?.eq("airflow.sdk._shared.configuration") {
        return Ok(());
    }
    let class = config::parser_class(m, true)?;
    let shared = py.import("airflow.sdk._shared.configuration")?;
    if !shared.hasattr("AirflowConfigParser")? {
        shared.add("AirflowConfigParser", &class)?;
    }
    m.add("AirflowSDKConfigParser", class)?;
    m.add("_secrets_backend_cache", PyDict::new(py))?;
    m.add_function(wrap_pyfunction!(retrieve_configuration_description, m)?)?;
    m.add_function(wrap_pyfunction!(create_default_config_parser, m)?)?;
    m.add_function(wrap_pyfunction!(get_sdk_expansion_variables, m)?)?;
    m.add_function(wrap_pyfunction!(get_airflow_config, m)?)?;
    m.add_function(wrap_pyfunction!(expand_env_var, m)?)?;
    m.add_function(wrap_pyfunction!(get_custom_secret_backend, m)?)?;
    m.add_function(wrap_pyfunction!(initialize_secrets_backends, m)?)?;
    m.add_function(wrap_pyfunction!(ensure_secrets_loaded, m)?)?;
    m.add_function(wrap_pyfunction!(clear_secrets_backends_cache, m)?)?;
    m.add_function(wrap_pyfunction!(initialize_config, m)?)?;
    m.add_function(wrap_pyfunction!(__getattr__, m)?)
}

pub(in crate::compat::python) fn methods(
    m: &Bound<'_, PyModule>,
    namespace: &Bound<'_, PyDict>,
) -> PyResult<()> {
    let method = m.py().import("functools")?.getattr("partialmethod")?;
    for (name, func) in [
        (
            "remove_all_read_configurations",
            wrap_pyfunction!(remove_all_read_configurations, m)?,
        ),
        (
            "expand_all_configuration_values",
            wrap_pyfunction!(expand_all_configuration_values, m)?,
        ),
        (
            "_get_custom_secret_backend",
            wrap_pyfunction!(_get_custom_secret_backend, m)?,
        ),
    ] {
        namespace.set_item(name, method.call1((func,))?)?;
    }
    Ok(())
}

#[pyfunction]
fn retrieve_configuration_description(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    config::description(py)
}

#[pyfunction]
fn expand_env_var(value: Bound<'_, PyAny>) -> PyResult<Bound<'_, PyAny>> {
    config::expand(value)
}

#[pyfunction]
fn get_sdk_expansion_variables(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    let vars = PyDict::new(py);
    vars.set_item("AIRFLOW_HOME", config::get_airflow_home(py)?)?;
    Ok(vars)
}

#[pyfunction]
pub(in crate::compat::python) fn create_default_config_parser<'py>(
    py: Python<'py>,
    configuration_description: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    config::build_defaults(configuration_description, &get_sdk_expansion_variables(py)?)
}

#[pyfunction]
fn get_airflow_config(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    config::get_airflow_config(py, &config::get_airflow_home(py)?)
}

pub(in crate::compat::python) fn read_config(parser: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = parser.py();
    let path = get_airflow_config(py)?;
    if let Err(err) = parser.call_method1("read", (&path,)) {
        py.import("logging")?
            .call_method1("getLogger", (MODULE,))?
            .call_method1(
                "warning",
                (
                    "Could not read airflow.cfg from %s: %s",
                    path,
                    err.value(py),
                ),
            )?;
    }
    Ok(())
}

#[pyfunction]
fn remove_all_read_configurations(parser: &Bound<'_, PyAny>) -> PyResult<()> {
    for section in parser.call_method0("sections")?.try_iter()? {
        parser.call_method1("remove_section", (section?,))?;
    }
    Ok(())
}

#[pyfunction]
pub(in crate::compat::python) fn expand_all_configuration_values(
    parser: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let py = parser.py();
    let vars = get_sdk_expansion_variables(py)?;
    for section in parser.call_method0("sections")?.try_iter()? {
        let section = section?;
        for item in parser.call_method1("items", (&section,))?.try_iter()? {
            let (key, value) = item?.extract::<(String, Bound<'_, PyAny>)>()?;
            if value.is_instance_of::<pyo3::types::PyString>()
                && !parser
                    .call_method1("is_template", (&section, &key))?
                    .is_truthy()?
            {
                match value.call_method("format", (), Some(&vars)) {
                    Ok(rendered) => {
                        parser.call_method1("set", (&section, key, rendered))?;
                    }
                    Err(e)
                        if e.is_instance_of::<PyKeyError>(py)
                            || e.is_instance_of::<PyValueError>(py)
                            || e.is_instance_of::<PyIndexError>(py) =>
                    {
                        ()
                    }
                    Err(e) => return Err(e),
                }
            }
        }
    }
    Ok(())
}

#[pyfunction]
fn initialize_config(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let parser = py
        .import(MODULE)?
        .getattr("AirflowSDKConfigParser")?
        .call0()?;
    if parser
        .call_method1("getboolean", ("core", "unit_test_mode"))?
        .is_truthy()?
    {
        parser.call_method0("load_test_config")?;
    }
    Ok(parser)
}

#[pyfunction]
fn __getattr__<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    if name != "conf" {
        return Err(PyAttributeError::new_err(name.to_owned()));
    }
    let conf = initialize_config(py)?;
    py.import(MODULE)?.setattr("conf", &conf)?;
    Ok(conf)
}

#[pyfunction(signature=(parser,worker_mode=None))]
fn _get_custom_secret_backend<'py>(
    parser: &Bound<'py, PyAny>,
    worker_mode: Option<bool>,
) -> PyResult<Bound<'py, PyAny>> {
    config::backend(parser, worker_mode.unwrap_or(true))
}

#[pyfunction(signature=(worker_mode=false))]
fn get_custom_secret_backend(py: Python<'_>, worker_mode: bool) -> PyResult<Bound<'_, PyAny>> {
    config::backend(&py.import(MODULE)?.getattr("conf")?, worker_mode)
}

const SERVER: [&str; 2] = [
    "airflow.secrets.environment_variables.EnvironmentVariablesBackend",
    "airflow.secrets.metastore.MetastoreBackend",
];

#[pyfunction(signature=(default_backends=None))]
fn initialize_secrets_backends(
    py: Python<'_>,
    default_backends: Option<Vec<String>>,
) -> PyResult<Bound<'_, PyList>> {
    let paths = default_backends.unwrap_or_else(|| SERVER.map(String::from).to_vec());
    let backends = PyList::empty(py);
    let custom = get_custom_secret_backend(py, paths != SERVER)?;
    if !custom.is_none() {
        backends.append(custom)?;
    }
    for path in paths {
        backends.append(
            crate::compat::objects::loader(py)?
                .call_method1("import_string", (path,))?
                .call0()?,
        )?;
    }
    if !backends.is_empty() {
        let connection = py
            .import("airflow.sdk.definitions.connection")?
            .getattr("Connection")?;
        for backend in backends.iter() {
            backend.call_method1("_set_connection_class", (&connection,))?;
        }
    }
    Ok(backends)
}

#[pyfunction(signature=(default_backends=None))]
fn ensure_secrets_loaded(
    py: Python<'_>,
    default_backends: Option<Vec<String>>,
) -> PyResult<Bound<'_, PyAny>> {
    let paths = default_backends.unwrap_or_else(|| SERVER.map(String::from).to_vec());
    let key = PyTuple::new(py, &paths)?;
    let cache = py.import(MODULE)?.getattr("_secrets_backend_cache")?;
    if !cache.contains(&key)? {
        let backends = initialize_secrets_backends(py, Some(paths))?;
        if backends.len() == key.len() {
            return Ok(backends.into_any());
        }
        cache.set_item(&key, backends)?;
    }
    cache.get_item(key)
}

#[pyfunction]
fn clear_secrets_backends_cache(py: Python<'_>) -> PyResult<()> {
    py.import(MODULE)?
        .getattr("_secrets_backend_cache")?
        .call_method0("clear")?;
    Ok(())
}
