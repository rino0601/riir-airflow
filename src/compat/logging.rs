use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyType};

pub(super) fn task_logger(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("logging")?.call_method1("getLogger", ("task",))
}

pub(super) fn sdk_base(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    static BASE: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
    BASE.get_or_try_init(py, || -> PyResult<_> {
        let ns = PyDict::new(py);
        let builtins = py.import("builtins")?;
        ns.set_item("__module__", "riir_airflow")?;
        ns.set_item(
            "log",
            builtins.call_method1("property", (wrap_pyfunction!(log, py)?,))?,
        )?;
        ns.set_item(
            "logger",
            builtins.call_method1("classmethod", (wrap_pyfunction!(logger, py)?,))?,
        )?;
        Ok(py
            .get_type::<PyType>()
            .call1(("_LoggingMixin", (), ns))?
            .unbind())
    })
    .map(|base| base.bind(py).clone())
}

#[pyfunction]
pub(super) fn log(s: Bound<'_, PyAny>) -> PyResult<Bound<'_, PyAny>> {
    named_logger(&s, &s.get_type())
}

#[pyfunction]
fn logger(cls: Bound<'_, PyType>) -> PyResult<Bound<'_, PyAny>> {
    named_logger(cls.as_any(), &cls)
}

fn named_logger<'py>(
    s: &Bound<'py, PyAny>,
    cls: &Bound<'py, PyType>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = s.py();
    let getattr = py.import("builtins")?.getattr("getattr")?;
    let configured = getattr.call1((s, "_logger_name", py.None()))?;
    let prefix = getattr.call1((s, "_log_config_logger_name", py.None()))?;
    let mut name = if configured.is_none() {
        format!("{}.{}", cls.module()?, cls.name()?)
    } else {
        configured.extract::<String>()?
    };
    if prefix.is_truthy()? {
        name = if name.is_empty() {
            prefix.extract()?
        } else {
            format!("{prefix}.{name}")
        };
    }
    py.import("logging")?.call_method1("getLogger", (name,))
}
