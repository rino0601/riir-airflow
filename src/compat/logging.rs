use pyo3::prelude::*;

pub(super) fn task_logger(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("logging")?.call_method1("getLogger", ("task",))
}
