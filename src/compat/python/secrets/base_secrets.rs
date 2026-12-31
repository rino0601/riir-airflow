use std::sync::OnceLock;

use pyo3::exceptions::{
    PyAttributeError, PyIndexError, PyModuleNotFoundError, PyNotImplementedError, PyTypeError,
    PyValueError,
};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyModule, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.secrets.base_secrets";

static SECRETS_MODULE: OnceLock<Py<PyModule>> = OnceLock::new();

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    if let Some(module) = SECRETS_MODULE.get() {
        return Ok(module.bind(py).clone());
    }
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(SECRETS_MODULE
        .get_or_init(|| module.unbind())
        .bind(py)
        .clone())
}

#[pyfunction]
fn _get_connection_class<'py>(backend: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = backend.py();
    match backend.getattr("_connection_class") {
        Ok(connection_class) if !connection_class.is_none() => return Ok(connection_class),
        Ok(_) => {}
        Err(error) if error.is_instance_of::<PyAttributeError>(py) => {}
        Err(error) => return Err(error),
    }

    let connection_class = match py.import("airflow.models") {
        Ok(models) => models.getattr("Connection")?,
        Err(e)
            if e.is_instance_of::<PyModuleNotFoundError>(py)
                && e.value(py).getattr("name")?.eq("airflow.models")? =>
        {
            py.import("airflow.sdk.definitions.connection")?
                .getattr("Connection")?
        }
        Err(e) => return Err(e),
    };
    backend.setattr("_connection_class", &connection_class)?;
    Ok(connection_class)
}

#[pyfunction]
fn _set_connection_class(
    backend: &Bound<'_, PyAny>,
    conn_class: &Bound<'_, PyType>,
) -> PyResult<()> {
    backend.setattr("_connection_class", conn_class)
}

#[pyfunction(signature=(path_prefix,secret_id,sep="/"))]
fn build_path(path_prefix: &str, secret_id: &str, sep: &str) -> String {
    format!("{path_prefix}{sep}{secret_id}")
}

#[pyfunction(signature=(_backend,conn_id,team_name=None))]
fn get_conn_value(
    _backend: &Bound<'_, PyAny>,
    conn_id: &Bound<'_, PyAny>,
    team_name: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let _ = (conn_id, team_name);
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction(signature=(_backend,key,team_name=None))]
fn get_variable(
    _backend: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    team_name: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let _ = (key, team_name);
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction]
fn get_config(_backend: &Bound<'_, PyAny>, key: &Bound<'_, PyAny>) {
    let _ = key;
}

fn accepts_team(method: &Bound<'_, PyAny>) -> PyResult<bool> {
    let py = method.py();
    let params = match py.import("inspect")?.call_method1("signature", (method,)) {
        Ok(sig) => sig.getattr("parameters")?,
        Err(e) if e.is_instance_of::<PyTypeError>(py) || e.is_instance_of::<PyValueError>(py) => {
            return Ok(true);
        }
        Err(e) => return Err(e),
    };
    if params.contains("team_name")? {
        return Ok(true);
    }
    for p in params.call_method0("values")?.try_iter()? {
        let p = p?;
        if p.getattr("kind")?.is(&p.getattr("VAR_KEYWORD")?) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[pyfunction(signature=(backend,conn_id,team_name=None))]
fn get_connection<'py>(
    backend: &Bound<'py, PyAny>,
    conn_id: &Bound<'py, PyAny>,
    team_name: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let method = backend.getattr("get_conn_value")?;
    let kwargs = PyDict::new(backend.py());
    kwargs.set_item("conn_id", conn_id)?;
    if accepts_team(&method)? {
        kwargs.set_item("team_name", team_name)?;
    }
    let value = method.call((), Some(&kwargs))?;
    if !value.is_truthy()? {
        return Ok(backend.py().None().into_bound(backend.py()));
    }
    let args = PyDict::new(backend.py());
    args.set_item("conn_id", conn_id)?;
    args.set_item("value", value)?;
    backend.call_method("deserialize_connection", (), Some(&args))
}

#[pyfunction]
fn deserialize_connection<'py>(
    backend: &Bound<'py, PyAny>,
    conn_id: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let class = backend.call_method0("_get_connection_class")?;
    backend.call_method1("_deserialize_connection_value", (class, conn_id, value))
}

#[pyfunction]
fn _deserialize_connection_value<'py>(
    conn_class: &Bound<'py, PyAny>,
    conn_id: &Bound<'py, PyAny>,
    value: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let value = value.trim();
    if value.is_empty() {
        return Err(PyIndexError::new_err("Empty connection value"));
    }
    let args = PyDict::new(conn_class.py());
    args.set_item("conn_id", conn_id)?;
    if value.starts_with('{') {
        args.set_item("value", value)?;
        return conn_class.call_method("from_json", (), Some(&args));
    }
    args.set_item("uri", value)?;
    if conn_class.hasattr("from_uri")? {
        conn_class.call_method("from_uri", (), Some(&args))
    } else {
        conn_class.call((), Some(&args))
    }
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let base = py.import("abc")?.getattr("ABC")?;
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    let bind = py.import("functools")?.getattr("partialmethod")?;
    for method in [
        wrap_pyfunction!(_get_connection_class, module)?,
        wrap_pyfunction!(_set_connection_class, module)?,
        wrap_pyfunction!(get_conn_value, module)?,
        wrap_pyfunction!(get_variable, module)?,
        wrap_pyfunction!(get_config, module)?,
        wrap_pyfunction!(get_connection, module)?,
        wrap_pyfunction!(deserialize_connection, module)?,
    ] {
        namespace.set_item(method.getattr("__name__")?, bind.call1((method,))?)?;
    }
    for method in [
        wrap_pyfunction!(build_path, module)?,
        wrap_pyfunction!(_deserialize_connection_value, module)?,
    ] {
        namespace.set_item(method.getattr("__name__")?, method)?;
    }
    let bases = PyTuple::new(py, [&base])?;
    let base_secrets_backend =
        py.get_type::<PyType>()
            .call1(("BaseSecretsBackend", bases, namespace))?;
    module.add("BaseSecretsBackend", base_secrets_backend)?;
    let search_path = PyList::new(
        py,
        [
            "airflow.secrets.environment_variables.EnvironmentVariablesBackend",
            "airflow.secrets.metastore.MetastoreBackend",
        ],
    )?;
    module.add("DEFAULT_SECRETS_SEARCH_PATH", search_path)
}
