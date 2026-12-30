pub(crate) mod node;

use pyo3::prelude::*;

pub(crate) fn package(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, "airflow.sdk.coordinators")?;
    module.add("__path__", pyo3::types::PyList::empty(py))?;
    Ok(module)
}
