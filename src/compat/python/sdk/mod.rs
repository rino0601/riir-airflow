pub(crate) mod bases;
pub(crate) mod definitions;
pub(crate) mod exceptions;
pub(crate) mod execution_time;
pub(crate) mod importers;
pub(crate) mod io;
pub(crate) mod lineage;
pub(crate) mod types;

use pyo3::prelude::*;

fn task_logger(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("logging")?.call_method1("getLogger", ("task",))
}
