use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::PyModule;

pub const MODULE_PATH: &str = "airflow.sdk.execution_time.xcom";

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let base = py
        .import(crate::compat::python::sdk::bases::xcom::MODULE_PATH)?
        .getattr("BaseXCom")?;
    module.add_function(wrap_pyfunction!(__getattr__, module)?)?;
    module.add("BaseXCom", &base)?;
    module.add_function(wrap_pyfunction!(resolve_xcom_backend, module)?)?;
    Ok(())
}

/// Resolve the configured Task SDK XCom backend class.
#[pyfunction(pass_module)]
fn resolve_xcom_backend<'py>(module: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyAny>> {
    let base = module.getattr("BaseXCom")?;
    let backend = module
        .getattr("conf")?
        .call_method1("getimport", ("core", "xcom_backend"))?;
    if backend.is_none() {
        return Ok(base);
    }
    let issubclass = module.py().import("builtins")?.getattr("issubclass")?;
    if !issubclass.call1((&backend, &base))?.is_truthy()? {
        return Err(PyTypeError::new_err(format!(
            "Your custom XCom class `{}` is not a subclass of `{}`.",
            backend.getattr("__name__")?,
            base.getattr("__name__")?,
        )));
    }
    Ok(backend)
}

#[pyfunction(pass_module)]
fn __getattr__<'py>(module: &Bound<'py, PyModule>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let value = match name {
        "conf" => py.import("airflow.sdk.configuration")?.getattr("conf")?,
        "XCom" => resolve_xcom_backend(module)?,
        _ => return Err(pyo3::exceptions::PyAttributeError::new_err(name.to_owned())),
    };
    module.setattr(name, &value)?;
    Ok(value)
}
