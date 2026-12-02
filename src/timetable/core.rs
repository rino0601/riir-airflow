use std::sync::OnceLock;

use pyo3::exceptions::PyNotImplementedError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyModule, PyTuple};

pub const MODULE_PATH: &str = "airflow.timetables.base";

static MODULE: OnceLock<Py<PyModule>> = OnceLock::new();

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    if let Some(module) = MODULE.get() {
        return Ok(module.bind(py).clone());
    }
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(MODULE.get_or_init(|| module.unbind()).bind(py).clone())
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("_defaults", super::defaults(module.py())?)?;
    module.add_function(wrap_pyfunction!(super::_validate, module)?)?;
    module.add_function(wrap_pyfunction!(_dag_run_exact, module)?)?;
    module.add_function(wrap_pyfunction!(_dag_run_interval, module)?)?;
    module.add_function(wrap_pyfunction!(_logical_date, module)?)?;
    module.add_function(wrap_pyfunction!(_coerce_datetime, module)?)?;
    module.add_function(wrap_pyfunction!(_group_asset_events, module)?)?;
    module.add_function(wrap_pyfunction!(_get_partition_mapper, module)?)?;
    module.add_function(wrap_pyfunction!(_iter_partition_dagrun_infos, module)?)?;
    module.add_function(wrap_pyfunction!(_resolve_partition_date, module)?)?;
    module.add_function(wrap_pyfunction!(_type_name, module)?)?;
    module.add_function(wrap_pyfunction!(_generate_run_id, module)?)?;
    module.add_function(wrap_pyfunction!(_next_dagrun_info_v2, module)?)?;
    module.add_function(wrap_pyfunction!(_next_run_info_from_dag_model, module)?)?;
    module.add_function(wrap_pyfunction!(_run_info_from_dag_run, module)?)?;
    module.add_function(wrap_pyfunction!(compute_rollup_fingerprint, module)?)?;
    let code = cpython_source();
    module.py().run(code.as_c_str(), Some(&module.dict()), None)
}

fn cpython_source() -> std::ffi::CString {
    std::ffi::CString::new(include_str!("core_types.py")).expect("Python class source has no NUL")
}

fn core_attr<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import(MODULE_PATH)?.getattr(name)
}

#[pyfunction]
fn _dag_run_exact<'py>(
    cls: &Bound<'py, PyAny>,
    at: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let interval = core_attr(cls.py(), "DataInterval")?.call_method1("exact", (at,))?;
    unpartitioned_run(cls, at, interval)
}

#[pyfunction]
fn _dag_run_interval<'py>(
    cls: &Bound<'py, PyAny>,
    start: &Bound<'py, PyAny>,
    end: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let interval = core_attr(cls.py(), "DataInterval")?.call1((start, end))?;
    unpartitioned_run(cls, end, interval)
}

fn unpartitioned_run<'py>(
    cls: &Bound<'py, PyAny>,
    run_after: &Bound<'py, PyAny>,
    interval: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = PyDict::new(cls.py());
    kwargs.set_item("run_after", run_after)?;
    kwargs.set_item("data_interval", interval)?;
    kwargs.set_item("partition_key", cls.py().None())?;
    kwargs.set_item("partition_date", cls.py().None())?;
    cls.call((), Some(&kwargs))
}

#[pyfunction]
fn _logical_date(info: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let interval = info.getattr("data_interval")?;
    if interval.is_truthy()? {
        return Ok(interval.getattr("start")?.unbind());
    }
    Ok(info.py().None())
}

#[pyfunction]
fn _coerce_datetime<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    value
        .py()
        .import("airflow._shared.timezones.timezone")?
        .call_method1("coerce_datetime", (value,))
}

#[pyfunction]
fn _group_asset_events<'py>(
    timetable: &Bound<'py, PyAny>,
    events: &Bound<'py, PyAny>,
    triggered_date: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = timetable.py();
    if !events.is_truthy()? {
        return Ok(PyTuple::empty(py).into_any());
    }
    if timetable.getattr("batch_asset_events")?.is_truthy()? {
        let group = PyTuple::new(py, [triggered_date, events])?;
        return Ok(PyTuple::new(py, [group])?.into_any());
    }
    let group = wrap_pyfunction!(_single_asset_event, py)?;
    py.import("builtins")?
        .getattr("map")?
        .call1((group, events))
}

#[pyfunction]
fn _single_asset_event<'py>(
    event: &Bound<'py, PyAny>,
) -> PyResult<(Bound<'py, PyAny>, Bound<'py, PyList>)> {
    Ok((
        _coerce_datetime(&event.getattr("timestamp")?)?,
        PyList::new(event.py(), [event])?,
    ))
}

#[pyfunction]
fn _get_partition_mapper(
    timetable: &Bound<'_, PyAny>,
    name: &Bound<'_, PyAny>,
    uri: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let class = timetable.get_type().getattr("__name__")?;
    let name = name.repr()?;
    let uri = uri.repr()?;
    Err(PyNotImplementedError::new_err(format!(
        "{class} is not partitioned and does not define a partition mapper (asset name={name}, uri={uri})."
    )))
}

#[pyfunction]
fn _iter_partition_dagrun_infos(timetable: &Bound<'_, PyAny>) -> PyResult<()> {
    let class = timetable.get_type().getattr("__name__")?;
    let message = if timetable.getattr("partitioned")?.is_truthy()? {
        format!("{class} is partitioned but does not implement iter_partition_dagrun_infos.")
    } else {
        format!("{class} is not partitioned")
    };
    Err(PyNotImplementedError::new_err(message))
}

#[pyfunction]
fn _resolve_partition_date<'py>(
    timetable: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
) -> PyResult<Py<PyAny>> {
    if key.is_none()
        || !timetable.getattr("partitioned")?.is_truthy()?
        || timetable.getattr("partitioned_at_runtime")?.is_truthy()?
    {
        return Ok(timetable.py().None());
    }
    Ok(timetable
        .call_method1("_decode_partition_date", (key,))?
        .unbind())
}

#[pyfunction]
fn _type_name<'py>(timetable: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let class = timetable.getattr("__class__")?;
    let module = class.getattr("__module__")?;
    for prefix in ["airflow.timetables.", "airflow.sdk.definitions.timetables."] {
        if module.call_method1("startswith", (prefix,))?.is_truthy()? {
            return class.getattr("__name__");
        }
    }
    timetable
        .py()
        .import("airflow._shared.module_loading")?
        .call_method1("qualname", (class,))
}

#[pyfunction]
fn _generate_run_id<'py>(
    run_type: &Bound<'py, PyAny>,
    run_after: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = PyDict::new(run_type.py());
    kwargs.set_item("suffix", run_after.call_method0("isoformat")?)?;
    run_type.call_method("generate_run_id", (), Some(&kwargs))
}

#[pyfunction]
fn _next_dagrun_info_v2<'py>(
    timetable: &Bound<'py, PyAny>,
    last_info: &Bound<'py, PyAny>,
    restriction: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let interval = if last_info.is_truthy()? {
        last_info.getattr("data_interval")?
    } else {
        last_info.clone()
    };
    let kwargs = PyDict::new(timetable.py());
    kwargs.set_item("last_automated_data_interval", interval)?;
    kwargs.set_item("restriction", restriction)?;
    timetable.call_method("next_dagrun_info", (), Some(&kwargs))
}

#[pyfunction]
fn _next_run_info_from_dag_model<'py>(
    timetable: &Bound<'py, PyAny>,
    dag_model: &Bound<'py, PyAny>,
) -> PyResult<Py<PyAny>> {
    let py = timetable.py();
    let dag = py.import("airflow.models.dag")?;
    let run_after = _coerce_datetime(&dag_model.getattr("next_dagrun_create_after")?)?;
    if run_after.is_none() {
        return Ok(py.None());
    }
    let interval = dag.call_method1("get_next_data_interval", (timetable, dag_model))?;
    let date = _coerce_datetime(&dag_model.getattr("next_dagrun_partition_date")?)?;
    let key = dag_model.getattr("next_dagrun_partition_key")?;
    Ok(dag_run_info(run_after, interval, date, key)?.unbind())
}

#[pyfunction]
fn _run_info_from_dag_run<'py>(
    timetable: &Bound<'py, PyAny>,
    dag_run: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let dag = timetable.py().import("airflow.models.dag")?;
    let run_after = _coerce_datetime(&dag_run.getattr("run_after")?)?;
    let interval = dag.call_method1("get_run_data_interval", (timetable, dag_run))?;
    let date = _coerce_datetime(&dag_run.getattr("partition_date")?)?;
    let key = dag_run.getattr("partition_key")?;
    dag_run_info(run_after, interval, date, key)
}

fn dag_run_info<'py>(
    run_after: Bound<'py, PyAny>,
    interval: Bound<'py, PyAny>,
    date: Bound<'py, PyAny>,
    key: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = run_after.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("run_after", run_after)?;
    kwargs.set_item("data_interval", interval)?;
    kwargs.set_item("partition_date", date)?;
    kwargs.set_item("partition_key", key)?;
    core_attr(py, "DagRunInfo")?.call((), Some(&kwargs))
}

#[pyfunction]
fn compute_rollup_fingerprint<'py>(timetable: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let py = timetable.py();
    let entries = PyDict::new(py);
    if !timetable.getattr("partitioned")?.is_truthy()? {
        return Ok(entries);
    }

    let assets = py.import("airflow.serialization.definitions.assets")?;
    let name_ref = assets.getattr("SerializedAssetNameRef")?;
    let uri_ref = assets.getattr("SerializedAssetUriRef")?;
    let encode = py
        .import("airflow.serialization.encoders")?
        .getattr("encode_partition_mapper")?;
    let condition = timetable.getattr("asset_condition")?;

    for asset in condition.call_method0("iter_assets")?.try_iter()? {
        let (key, _): (Bound<'_, PyAny>, Bound<'_, PyAny>) = asset?.extract()?;
        let name = key.getattr("name")?;
        let uri = key.getattr("uri")?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("name", &name)?;
        kwargs.set_item("uri", &uri)?;
        let mapper = timetable.call_method("get_partition_mapper", (), Some(&kwargs))?;
        entries.set_item(format!("{name}|{uri}"), encode.call1((mapper,))?)?;
    }
    for asset in condition.call_method0("iter_asset_refs")?.try_iter()? {
        let asset = asset?;
        let kwargs = PyDict::new(py);
        let key = if asset.is_instance(&name_ref)? {
            let name = asset.getattr("name")?;
            kwargs.set_item("name", &name)?;
            format!("{name}|")
        } else if asset.is_instance(&uri_ref)? {
            let uri = asset.getattr("uri")?;
            kwargs.set_item("uri", &uri)?;
            format!("|{uri}")
        } else {
            continue;
        };
        let mapper = timetable.call_method("get_partition_mapper", (), Some(&kwargs))?;
        entries.set_item(key, encode.call1((mapper,))?)?;
    }

    let sorted = py
        .import("builtins")?
        .getattr("sorted")?
        .call1((entries.items(),))?;
    PyDict::from_sequence(&sorted)
}
