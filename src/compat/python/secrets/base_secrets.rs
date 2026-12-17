use std::sync::OnceLock;

use pyo3::exceptions::PyAttributeError;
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
fn _core_connection_class<'py>(backend: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = backend.py();
    match backend.getattr("_connection_class") {
        Ok(connection_class) if !connection_class.is_none() => return Ok(connection_class),
        Ok(_) => {}
        Err(error) if error.is_instance_of::<PyAttributeError>(py) => {}
        Err(error) => return Err(error),
    }

    let connection_class = py.import("airflow.models")?.getattr("Connection")?;
    backend.setattr("_connection_class", &connection_class)?;
    Ok(connection_class)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.add_function(wrap_pyfunction!(_core_connection_class, module)?)?;
    // Inherit the upstream shared ABC so provider subclasses keep its contract.
    let base = py
        .import("airflow._shared.secrets_backend.base")?
        .getattr("BaseSecretsBackend")?;
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item(
        "__doc__",
        "Base class for secrets backend with Core Connection as default.",
    )?;
    namespace.set_item(
        "_get_connection_class",
        py.import("functools")?
            .getattr("partialmethod")?
            .call1((wrap_pyfunction!(_core_connection_class, module)?,))?,
    )?;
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
