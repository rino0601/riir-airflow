use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyString};

pub const MODULE_PATH: &str = "airflow.sdk.bases.operatorlink";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

/// XCom key used to store the full link, unless overridden by the subclass.
#[pyfunction]
fn xcom_key<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let class_name = instance.getattr("__class__")?.getattr("__name__")?;
    PyString::new(instance.py(), "_link_{}").call_method1("format", (class_name,))
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    let namespace = PyDict::new(py);
    namespace.set_item("__name__", MODULE_PATH)?;
    namespace.set_item("_xcom_key", wrap_pyfunction!(xcom_key, &module)?)?;
    // ABCMeta and attrs supply the descriptors and class behavior used by Python subclasses.
    py.run(
        c"
from __future__ import annotations
from abc import ABCMeta, abstractmethod
from typing import ClassVar

import attrs

@attrs.define
class BaseOperatorLink(metaclass=ABCMeta):
    \"\"\"Define an extra link displayed for an operator in the task UI.\"\"\"

    operators: ClassVar[list[type[BaseOperator]]] = []

    @property
    @abstractmethod
    def name(self) -> str:
        \"\"\"Label of the link in the task UI.\"\"\"

    xcom_key = property(_xcom_key)

    @abstractmethod
    def get_link(self, operator: BaseOperator, *, ti_key: TaskInstanceKey) -> str:
        \"\"\"Return the external link for the operator and task instance key.\"\"\"
",
        Some(&namespace),
        None,
    )?;
    module.add(
        "BaseOperatorLink",
        namespace.as_any().get_item("BaseOperatorLink")?,
    )?;
    Ok(module)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || create_module(py).map(Bound::unbind))?
        .bind(py)
        .clone())
}
