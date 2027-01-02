pub(crate) mod api_fastapi;
pub(crate) mod configuration;
pub(crate) mod dag_processing;
pub(crate) mod exceptions;
pub(crate) mod executors;
pub(crate) mod hooks;
pub(crate) mod listeners;
pub(crate) mod plugins_manager;
pub(crate) mod policies;
pub(crate) mod sdk;
pub(crate) mod secrets;
pub(crate) mod timetables;
pub(crate) mod triggers;
pub(crate) mod utils;

use pyo3::prelude::*;

pub(super) fn package(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, "airflow")?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add(
        "DeprecatedImportWarning",
        module.py().get_type::<DeprecatedImportWarning>(),
    )?;
    let folder = configuration::plugins_folder(module.py())?;
    let paths = module.py().import("sys")?.getattr("path")?;
    if folder.is_truthy()? && !paths.contains(&folder)? {
        paths.call_method1("append", (folder,))?;
    }
    module.add("__version__", "3.4.0")?;
    module.add("__all__", vec!["__version__", "DAG", "Asset", "XComArg"])?;
    module.add_function(wrap_pyfunction!(__getattr__, module)?)?;
    Ok(())
}

#[pyfunction]
fn __getattr__(py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
    match name {
        "DAG" | "Asset" | "XComArg" => Ok(py.import("airflow.sdk")?.getattr(name)?.unbind()),
        _ => Err(pyo3::exceptions::PyAttributeError::new_err(name.to_owned())),
    }
}

pyo3::create_exception!(
    airflow,
    DeprecatedImportWarning,
    pyo3::exceptions::PyFutureWarning
);
