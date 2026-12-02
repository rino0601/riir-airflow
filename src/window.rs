use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyFrozenSet, PyList, PyString};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.partition_mappers.window";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn init_direction(instance: &Bound<'_, PyAny>, direction: &Bound<'_, PyAny>) -> PyResult<()> {
    let direction = instance.getattr("Direction")?.call1((direction,))?;
    instance.setattr("direction", direction)
}

#[pyfunction]
fn serialize<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let data = PyDict::new(instance.py());
    data.set_item(
        "direction",
        instance.getattr("direction")?.getattr("value")?,
    )?;
    Ok(data)
}

#[pyfunction]
fn deserialize<'py>(
    cls: &Bound<'py, PyAny>,
    data: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let direction = cls
        .getattr("Direction")?
        .call1((data.get_item("direction")?,))?;
    let kwargs = PyDict::new(cls.py());
    kwargs.set_item("direction", direction)?;
    cls.call((), Some(&kwargs))
}

#[pyfunction]
fn convert_segments<'py>(segments: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyFrozenSet>> {
    let py = segments.py();
    let string_type = py.get_type::<PyString>();
    // Validate every key before hashing or removing duplicates.
    let validated = PyList::empty(py);
    for (index, item) in segments.try_iter()?.enumerate() {
        let item = item?;
        if !item.is_instance(string_type.as_any())? {
            let message = PyString::new(
                py,
                "SegmentWindow segment keys must be str; got {!r} at index {}: {!r}",
            )
            .call_method1(
                "format",
                (item.get_type().getattr("__name__")?, index, item),
            )?;
            return Err(PyValueError::new_err(message.unbind()));
        }
        if !item.is_truthy()? {
            return Err(PyValueError::new_err(format!(
                "SegmentWindow segment keys must be non-empty; got an empty string at index {index}."
            )));
        }
        validated.append(item)?;
    }
    let result = py
        .get_type::<PyFrozenSet>()
        .call1((validated,))?
        .cast_into::<PyFrozenSet>()?;
    if result.is_empty() {
        return Err(PyValueError::new_err(
            "SegmentWindow requires at least one segment key; got an empty iterable.",
        ));
    }
    Ok(result)
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    let namespace = module.dict();
    namespace.set_item(
        "_init_direction",
        wrap_pyfunction!(init_direction, &module)?,
    )?;
    namespace.set_item("_serialize", wrap_pyfunction!(serialize, &module)?)?;
    namespace.set_item("_deserialize", wrap_pyfunction!(deserialize, &module)?)?;
    namespace.set_item(
        "_validate_segments",
        wrap_pyfunction!(convert_segments, &module)?,
    )?;

    // Python supplies method binding, the nested enum and the attrs data model.
    py.run(
        c"
from __future__ import annotations

from datetime import datetime
from enum import Enum
from typing import TYPE_CHECKING, Any, ClassVar

import attrs
if TYPE_CHECKING:
    from collections.abc import Iterable


class Window:
    \"\"\"Describes which upstream keys roll up into one downstream partition.

    A RollupMapper pairs this declaration with an upstream mapper that
    normalizes the keys. The scheduler expands the window using the
    corresponding Airflow core type.
    FORWARD is the default and starts at the upstream key. BACKWARD
    ends at that key. A sliding window also requires the paired mapper
    to return every downstream partition that uses each upstream key.
    \"\"\"

    class Direction(str, Enum):
        \"\"\"Direction of fan-out relative to the upstream key.\"\"\"

        BACKWARD = 'backward'
        FORWARD = 'forward'

    expected_decoded_type: ClassVar[type] = str

    def __init__(self, *, direction: Window.Direction = Direction.FORWARD) -> None:
        _init_direction(self, direction)

    def serialize(self) -> dict[str, Any]:
        return _serialize(self)

    @classmethod
    def deserialize(cls, data: dict[str, Any]) -> Window:
        return _deserialize(cls, data)


class HourWindow(Window):
    \"\"\"Sixty consecutive minute keys making up one hour.\"\"\"

    expected_decoded_type: ClassVar[type] = datetime


class DayWindow(Window):
    \"\"\"Twenty-four consecutive hourly keys making up one day.\"\"\"

    expected_decoded_type: ClassVar[type] = datetime


class WeekWindow(Window):
    \"\"\"Seven consecutive daily keys making up one week.\"\"\"

    expected_decoded_type: ClassVar[type] = datetime


class MonthWindow(Window):
    \"\"\"All daily keys making up one calendar month.\"\"\"

    expected_decoded_type: ClassVar[type] = datetime


class QuarterWindow(Window):
    \"\"\"Three consecutive monthly keys making up one calendar quarter.\"\"\"

    expected_decoded_type: ClassVar[type] = datetime


class YearWindow(Window):
    \"\"\"Twelve consecutive monthly keys making up one calendar year.\"\"\"

    expected_decoded_type: ClassVar[type] = datetime


def _convert_segments(segments: Iterable[str]) -> frozenset[str]:
    return _validate_segments(segments)


@attrs.define
class SegmentWindow(Window):
    \"\"\"A fixed set of string keys for a categorical rollup.

    Accepts any iterable of non-empty strings, removes duplicate keys,
    and raises ValueError if the iterable is empty or contains an invalid key.
    \"\"\"

    expected_decoded_type: ClassVar[type] = str

    _segments: frozenset[str] = attrs.field(converter=_convert_segments)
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
