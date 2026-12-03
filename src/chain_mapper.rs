use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyList, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.partition_mappers.chain";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn _compose_mappers<'py>(
    mapper0: Bound<'py, PyAny>,
    mapper1: Bound<'py, PyAny>,
    mappers: &Bound<'py, PyTuple>,
) -> PyResult<Bound<'py, PyList>> {
    let mut chain = Vec::with_capacity(2 + mappers.len());
    chain.extend([mapper0, mapper1]);
    chain.extend(mappers.iter());
    PyList::new(mappers.py(), chain)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(_compose_mappers, module)?)?;
    // Use the active base so attrs and the SDK serializer see the same class hierarchy.
    module.py().run(
        c"
from __future__ import annotations

import attrs

from airflow.sdk.definitions.partition_mappers.base import PartitionMapper


@attrs.define(init=False)
class ChainMapper(PartitionMapper):
    \"\"\"Partition mapper that applies multiple mappers sequentially.\"\"\"

    mappers: list[PartitionMapper]

    def __init__(
        self,
        mapper0: PartitionMapper,
        mapper1: PartitionMapper,
        /,
        *mappers: PartitionMapper,
        max_downstream_keys: int | None = None,
    ) -> None:
        self.__attrs_init__(
            mappers=_compose_mappers(mapper0, mapper1, mappers),
            max_downstream_keys=max_downstream_keys,
        )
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
