use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyInt, PyString};

use crate::wait_policy;

pub const MODULE_PATH: &str = "airflow.sdk.definitions.partition_mappers.base";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn validate_max_downstream_keys(
    _instance: &Bound<'_, PyAny>,
    _attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    if value.is_none()
        || (value.is_instance(value.py().get_type::<PyInt>().as_any())? && !value.lt(1)?)
    {
        return Ok(());
    }
    let message = PyString::new(
        value.py(),
        "max_downstream_keys must be a positive integer or None, got {!r}",
    )
    .call_method1("format", (value,))?;
    Err(PyValueError::new_err(message.unbind()))
}

#[pyfunction]
fn validate_rollup(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let mapper = instance.getattr("upstream_mapper")?;
    let window = instance.getattr("window")?;
    let mapper_type = mapper.getattr("expected_decoded_type")?;
    let window_type = window.getattr("expected_decoded_type")?;
    if mapper_type.is(&window_type) {
        return Ok(());
    }
    let message = PyString::new(
        instance.py(),
        "{} expects decoded values of type {!r}, but {} decodes to {!r}. Pair a window and an upstream mapper whose 'expected_decoded_type' match.",
    )
    .call_method1(
        "format",
        (
            window.get_type().getattr("__name__")?,
            window_type.getattr("__name__")?,
            mapper.get_type().getattr("__name__")?,
            mapper_type.getattr("__name__")?,
        ),
    )?;
    Err(PyTypeError::new_err(message.unbind()))
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    let namespace = module.dict();
    let policies = wait_policy::module(py)?;
    for name in ["WaitForAll", "WaitPolicy"] {
        module.add(name, policies.getattr(name)?)?;
    }
    namespace.set_item(
        "_validate_max_downstream_keys",
        wrap_pyfunction!(validate_max_downstream_keys, &module)?,
    )?;
    namespace.set_item(
        "_validate_rollup",
        wrap_pyfunction!(validate_rollup, &module)?,
    )?;

    // attrs supplies the data model that SDK and plugin subclasses extend.
    py.run(
        c"
from __future__ import annotations

from typing import TYPE_CHECKING, ClassVar

import attrs

if TYPE_CHECKING:
    from airflow.sdk.definitions.partition_mappers.window import Window


@attrs.define
class PartitionMapper:
    \"\"\"Base class for mapping asset event keys to Dag run partitions.\"\"\"

    is_rollup: ClassVar[bool] = False
    expected_decoded_type: ClassVar[type] = str

    max_downstream_keys: int | None = attrs.field(
        default=None, kw_only=True, validator=_validate_max_downstream_keys
    )


@attrs.define
class RollupMapper(PartitionMapper):
    \"\"\"Rolls up many upstream keys into one downstream partition.

    The upstream mapper normalizes the keys, the window declares the expected
    keys, and the wait policy controls when the Dag run fires. The default
    WaitForAll policy requires every expected key.
    \"\"\"

    is_rollup: ClassVar[bool] = True

    upstream_mapper: PartitionMapper = attrs.field(kw_only=True)
    window: Window = attrs.field(kw_only=True)
    wait_policy: WaitPolicy = attrs.field(factory=WaitForAll, kw_only=True)

    def __attrs_post_init__(self) -> None:
        _validate_rollup(self)
",
        Some(&namespace),
        None,
    )?;
    Ok(module)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || create_module(py).map(Bound::unbind))?
        .bind(py)
        .clone())
}
