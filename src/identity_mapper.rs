use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;

pub const MODULE_PATH: &str = "airflow.sdk.definitions.partition_mappers.identity";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn _to_downstream(key: Py<PyAny>) -> Py<PyAny> {
    key
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(_to_downstream, module)?)?;
    // Use the active base and preserve its attrs constructor and subclass behavior.
    module.py().run(
        c"
from __future__ import annotations

from airflow.sdk.definitions.partition_mappers.base import PartitionMapper


class IdentityMapper(PartitionMapper):
    \"\"\"Partition mapper that does not change the key.\"\"\"

    def to_downstream(self, key: str) -> str:
        return _to_downstream(key)
",
        Some(&module.dict()),
        None,
    )
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || {
            let module = PyModule::new(py, MODULE_PATH)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            Ok::<_, PyErr>(module.unbind())
        })?
        .bind(py)
        .clone())
}
