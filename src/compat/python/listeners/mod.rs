pub(crate) mod listener;

use pyo3::prelude::*;

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, "airflow.listeners")?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let marker = module.py().import("pluggy")?.getattr("HookimplMarker")?;
    module.add("hookimpl", marker.call1(("airflow",))?)?;
    module.add("__all__", vec!["hookimpl"])
}
