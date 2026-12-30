pub(crate) mod node;

use pyo3::prelude::*;

pub(crate) fn package(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    // The loader supplies the package path, preserving installed child modules.
    PyModule::new(py, "airflow.sdk.coordinators")
}
