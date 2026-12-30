use pyo3::prelude::*;

// Discovery only needs the public base for subclass checks.
#[pyclass(subclass, module = "airflow.sdk.coordinators.node")]
pub(crate) struct NodeCoordinator;

pub(crate) fn package(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, "airflow.sdk.coordinators.node")?;
    module.add("__path__", pyo3::types::PyList::empty(py))?;
    module.add_class::<NodeCoordinator>()?;
    Ok(module)
}
