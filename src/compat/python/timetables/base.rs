use std::sync::OnceLock;

use pyo3::exceptions::PyNotImplementedError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyIterator, PyList, PyModule, PyTuple};

use crate::compat::class::{Binding, ClassNamespace, DefaultValue, Parameter, parameters};
use crate::compat::timezone::_coerce_datetime;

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
    let py = module.py();
    let serialized_asset = py
        .import("airflow.serialization.definitions.assets")?
        .getattr("SerializedAssetBase")?;
    module.add("SerializedAssetBase", &serialized_asset)?;
    initialize(module, &serialized_asset)
}

#[pyfunction]
pub(crate) fn standalone(module: &Bound<'_, PyModule>) -> PyResult<()> {
    initialize(module, &module.py().import("builtins")?.getattr("object")?)
}

fn initialize<'py>(
    module: &Bound<'py, PyModule>,
    serialized_asset: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let py = module.py();
    let typing = py.import("typing")?;
    module.add("datetime", py.import("datetime")?)?;
    for name in [
        "Any",
        "NamedTuple",
        "NotRequired",
        "Protocol",
        "TypedDict",
        "runtime_checkable",
    ] {
        module.add(name, typing.getattr(name)?)?;
    }

    let class = ClassNamespace::new(
        module,
        "PartitionMapperInfo",
        "JSON-serializable snapshot of an asset's partition mapper.",
    )?;
    class.fields(&[
        ("is_rollup", "bool"),
        ("name", "NotRequired[str]"),
        ("uri", "NotRequired[str]"),
    ])?;
    class.register(&typing.getattr("TypedDict")?)?;

    register_run_types(module, &typing.getattr("NamedTuple")?)?;
    register_null_asset(module, serialized_asset)?;
    register_timetable(module, &typing)?;
    module.add_function(wrap_pyfunction!(compute_rollup_fingerprint, module)?)
}

fn register_run_types<'py>(
    module: &Bound<'py, PyModule>,
    named_tuple: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let class = ClassNamespace::new(
        module,
        "DataInterval",
        "The timezone-aware start and end of a run's data interval.",
    )?;
    class.fields(&[("start", "DateTime"), ("end", "DateTime")])?;
    class.method(
        "exact",
        Binding::Class,
        parameters![cls, at: "DateTime"],
        Some("DataInterval"),
        None,
        Some(wrap_pyfunction!(_data_interval_exact, module)?.into_any()),
    )?;
    class.register(named_tuple)?;

    let class = ClassNamespace::new(
        module,
        "TimeRestriction",
        "Inclusive earliest and latest scheduling bounds, with a catchup policy.",
    )?;
    class.fields(&[
        ("earliest", "DateTime | None"),
        ("latest", "DateTime | None"),
        ("catchup", "bool"),
    ])?;
    class.register(named_tuple)?;

    let class = ClassNamespace::new(
        module,
        "DagRunInfo",
        "The time, data interval, and optional partition of a scheduled run.",
    )?;
    class.fields(&[
        ("run_after", "DateTime"),
        ("data_interval", "DataInterval | None"),
        ("partition_date", "DateTime | None"),
        ("partition_key", "str | None"),
    ])?;
    for name in ["partition_date", "partition_key"] {
        class.namespace.set_item(name, module.py().None())?;
    }
    class.method(
        "exact",
        Binding::Class,
        parameters![cls, at: "DateTime"],
        Some("DagRunInfo"),
        None,
        Some(wrap_pyfunction!(_dag_run_exact, module)?.into_any()),
    )?;
    class.method(
        "interval",
        Binding::Class,
        parameters![cls, start: "DateTime", end: "DateTime"],
        Some("DagRunInfo"),
        None,
        Some(wrap_pyfunction!(_dag_run_interval, module)?.into_any()),
    )?;
    class.method(
        "logical_date",
        Binding::Property,
        parameters![self: "DagRunInfo"],
        Some("DateTime | None"),
        None,
        Some(wrap_pyfunction!(_logical_date, module)?.into_any()),
    )?;
    class.register(named_tuple)
}

fn register_null_asset<'py>(
    module: &Bound<'py, PyModule>,
    base: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let class = ClassNamespace::new(module, "_NullAsset", "")?;
    class.namespace.set_item("__doc__", module.py().None())?;
    class.namespace.set_item("requires_batching", false)?;
    class.method(
        "__bool__",
        Binding::Instance,
        parameters![self],
        Some("bool"),
        None,
        Some(wrap_pyfunction!(_false, module)?.into_any()),
    )?;
    class.method(
        "as_expression",
        Binding::Instance,
        parameters![self],
        Some("Any"),
        None,
        None,
    )?;
    for (name, returns) in [
        (
            "iter_assets",
            "Iterator[tuple[SerializedAssetUniqueKey, SerializedAsset]]",
        ),
        (
            "iter_asset_aliases",
            "Iterator[tuple[str, SerializedAssetAlias]]",
        ),
        ("iter_asset_refs", "Iterator[SerializedAssetRef]"),
    ] {
        class.method(
            name,
            Binding::Instance,
            parameters![self],
            Some(returns),
            None,
            Some(wrap_pyfunction!(_empty_iterator, module)?.into_any()),
        )?;
    }
    class.method(
        "iter_dag_dependencies",
        Binding::Instance,
        parameters![self, source, target],
        Some("Iterator[DagDependency]"),
        None,
        Some(wrap_pyfunction!(_empty_dependencies, module)?.into_any()),
    )?;
    class.register(base)
}

fn register_timetable<'py>(
    module: &Bound<'py, PyModule>,
    typing: &Bound<'py, PyModule>,
) -> PyResult<()> {
    let py = module.py();
    let class = ClassNamespace::new(
        module,
        "Timetable",
        "Protocol for Core timetables that schedule Dag runs.",
    )?;
    class.fields(&[
        ("description", "str"),
        ("periodic", "bool"),
        ("can_be_scheduled", "bool"),
        ("run_ordering", "Sequence[str]"),
        ("active_runs_limit", "int | None"),
        ("asset_condition", "SerializedAssetBase"),
        ("batch_asset_events", "bool"),
        ("partitioned", "bool"),
        ("asset_triggered", "bool"),
        ("asset_gated", "bool"),
        ("partitioned_at_runtime", "bool"),
    ])?;
    class
        .namespace
        .update(crate::compat::python::sdk::bases::timetable::defaults(py)?.as_mapping())?;
    class.namespace.set_item("description", "")?;
    class.namespace.set_item("periodic", true)?;
    class
        .namespace
        .set_item("run_ordering", ("data_interval_end", "logical_date"))?;
    class
        .namespace
        .set_item("asset_condition", module.getattr("_NullAsset")?.call0()?)?;
    class.namespace.set_item("batch_asset_events", false)?;
    class.namespace.set_item("partitioned", false)?;

    macro_rules! method {
        ($name:ident, $binding:ident, $params:expr, $returns:literal, $callback:ident) => {
            class.method(
                stringify!($name),
                Binding::$binding,
                $params,
                Some($returns),
                None,
                Some(wrap_pyfunction!($callback, module)?.into_any()),
            )?
        };
        ($name:ident, $binding:ident, $params:expr, $returns:literal) => {
            class.method(
                stringify!($name),
                Binding::$binding,
                $params,
                Some($returns),
                None,
                None,
            )?
        };
    }

    method!(
        group_asset_events,
        Instance,
        parameters![self, events: "Sequence[AssetEvent]", triggered_date: "DateTime"],
        "Iterable[tuple[DateTime, Sequence[AssetEvent]]]",
        _deferred_asset_groups
    );
    method!(
        get_partition_mapper,
        Instance,
        parameters![self; name: "str" = EmptyString, uri: "str" = EmptyString,],
        "PartitionMapper",
        _get_partition_mapper
    );
    method!(
        iter_partition_dagrun_infos,
        Instance,
        parameters![self; earliest: "datetime.datetime", latest: "datetime.datetime",],
        "Iterable[DagRunInfo]",
        _iter_partition_dagrun_infos
    );
    method!(
        localize_partition_datetime,
        Instance,
        parameters![self, dt: "datetime.datetime"],
        "DateTime",
        _localize_partition_datetime
    );
    method!(
        resolve_partition_date,
        Instance,
        parameters![self, partition_key: "str | None"],
        "datetime.datetime | None",
        _resolve_partition_date
    );
    method!(
        _decode_partition_date,
        Instance,
        parameters![self, partition_key: "str"],
        "datetime.datetime | None"
    );
    method!(
        partition_mapper_info,
        Property,
        parameters![self],
        "list[PartitionMapperInfo]",
        _partition_mapper_info
    );
    method!(
        deserialize,
        Class,
        parameters![cls, data: "dict[str, Any]"],
        "Timetable",
        _deserialize
    );
    method!(
        serialize,
        Instance,
        parameters![self],
        "dict[str, Any]",
        _serialize
    );
    method!(validate, Instance, parameters![self], "None");
    method!(summary, Property, parameters![self], "str", _summary);
    method!(type_name, Property, parameters![self], "str", _type_name);
    method!(
        infer_manual_data_interval,
        Instance,
        parameters![self; run_after: "DateTime",],
        "DataInterval",
        _infer_manual_data_interval
    );
    method!(
        next_dagrun_info,
        Instance,
        parameters![self; last_automated_data_interval: "DataInterval | None", restriction: "TimeRestriction",],
        "DagRunInfo | None",
        _next_dagrun_info
    );
    method!(
        generate_run_id,
        Instance,
        parameters![self; run_type: "DagRunType", run_after: "DateTime", data_interval: "DataInterval | None"; **extra],
        "str",
        _generate_run_id
    );
    method!(
        next_dagrun_info_v2,
        Instance,
        parameters![self; last_dagrun_info: "DagRunInfo | None", restriction: "TimeRestriction",],
        "DagRunInfo | None",
        _next_dagrun_info_v2
    );
    method!(
        next_run_info_from_dag_model,
        Instance,
        parameters![self; dag_model: "DagModel",],
        "DagRunInfo | None",
        _next_run_info_from_dag_model
    );
    method!(
        run_info_from_dag_run,
        Instance,
        parameters![self; dag_run: "DagRun",],
        "DagRunInfo",
        _run_info_from_dag_run
    );

    let timetable = class.build(&typing.getattr("Protocol")?)?;
    module.add(
        "Timetable",
        typing.call_method1("runtime_checkable", (timetable,))?,
    )
}

fn core_attr<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import(MODULE_PATH)?.getattr(name)
}

#[pyfunction]
fn _data_interval_exact<'py>(
    cls: &Bound<'py, PyAny>,
    at: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = PyDict::new(cls.py());
    kwargs.set_item("start", at)?;
    kwargs.set_item("end", at)?;
    cls.call((), Some(&kwargs))
}

#[pyfunction]
fn _false(_asset: &Bound<'_, PyAny>) -> bool {
    false
}

#[pyfunction]
fn _empty_iterator<'py>(asset: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyIterator>> {
    PyTuple::empty(asset.py()).try_iter()
}

#[pyfunction]
fn _empty_dependencies<'py>(
    asset: &Bound<'py, PyAny>,
    _source: &Bound<'py, PyAny>,
    _target: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyIterator>> {
    _empty_iterator(asset)
}

#[pyfunction]
fn _partition_mapper_info<'py>(timetable: &Bound<'py, PyAny>) -> Bound<'py, PyList> {
    PyList::empty(timetable.py())
}

#[pyfunction]
fn _deserialize<'py>(
    cls: &Bound<'py, PyAny>,
    _data: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    cls.call0()
}

#[pyfunction]
fn _serialize<'py>(timetable: &Bound<'py, PyAny>) -> Bound<'py, PyDict> {
    PyDict::new(timetable.py())
}

#[pyfunction]
fn _summary<'py>(timetable: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    timetable.get_type().getattr("__name__")
}

#[pyfunction(signature = (_timetable, *, run_after))]
fn _infer_manual_data_interval(
    _timetable: &Bound<'_, PyAny>,
    run_after: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let _ = run_after;
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction(signature = (_timetable, *, last_automated_data_interval, restriction))]
fn _next_dagrun_info(
    _timetable: &Bound<'_, PyAny>,
    last_automated_data_interval: &Bound<'_, PyAny>,
    restriction: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let _ = (last_automated_data_interval, restriction);
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction]
fn _localize_partition_datetime<'py>(
    _timetable: &Bound<'py, PyAny>,
    dt: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    _coerce_datetime(dt.clone())
}

#[pyfunction]
fn _deferred_asset_groups<'py>(
    timetable: &Bound<'py, PyAny>,
    events: &Bound<'py, PyAny>,
    triggered_date: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = timetable.py();
    // Defer grouping until the first iteration, as with yield from.
    let groups = py.import("builtins")?.getattr("map")?.call1((
        wrap_pyfunction!(_group_asset_events, py)?,
        (timetable,),
        (events,),
        (triggered_date,),
    ))?;
    py.import("itertools")?
        .getattr("chain")?
        .call_method1("from_iterable", (groups,))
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
        _coerce_datetime(event.getattr("timestamp")?)?,
        PyList::new(event.py(), [event])?,
    ))
}

#[pyfunction(signature = (timetable, **kwargs))]
fn _get_partition_mapper(
    timetable: &Bound<'_, PyAny>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let repr = |key| -> PyResult<String> {
        match kwargs
            .map(|values| values.get_item(key))
            .transpose()?
            .flatten()
        {
            Some(value) => Ok(value.repr()?.to_cow()?.into_owned()),
            None => Ok("''".to_owned()),
        }
    };
    let class = timetable.get_type().getattr("__name__")?;
    let name = repr("name")?;
    let uri = repr("uri")?;
    Err(PyNotImplementedError::new_err(format!(
        "{class} is not partitioned and does not define a partition mapper (asset name={name}, uri={uri})."
    )))
}

#[pyfunction(signature = (timetable, *, earliest, latest))]
fn _iter_partition_dagrun_infos(
    timetable: &Bound<'_, PyAny>,
    earliest: &Bound<'_, PyAny>,
    latest: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let _ = (earliest, latest);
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
    crate::compat::objects::qualname(&class)
}

#[pyfunction(signature = (_timetable, /, *, run_type, run_after, data_interval, **extra))]
fn _generate_run_id<'py>(
    _timetable: &Bound<'py, PyAny>,
    run_type: &Bound<'py, PyAny>,
    run_after: &Bound<'py, PyAny>,
    data_interval: &Bound<'py, PyAny>,
    extra: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let _ = (data_interval, extra);
    let kwargs = PyDict::new(run_type.py());
    kwargs.set_item("suffix", run_after.call_method0("isoformat")?)?;
    run_type.call_method("generate_run_id", (), Some(&kwargs))
}

#[pyfunction(signature = (timetable, *, last_dagrun_info, restriction))]
fn _next_dagrun_info_v2<'py>(
    timetable: &Bound<'py, PyAny>,
    last_dagrun_info: &Bound<'py, PyAny>,
    restriction: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let interval = if last_dagrun_info.is_truthy()? {
        last_dagrun_info.getattr("data_interval")?
    } else {
        last_dagrun_info.clone()
    };
    let kwargs = PyDict::new(timetable.py());
    kwargs.set_item("last_automated_data_interval", interval)?;
    kwargs.set_item("restriction", restriction)?;
    timetable.call_method("next_dagrun_info", (), Some(&kwargs))
}

#[pyfunction(signature = (timetable, *, dag_model))]
fn _next_run_info_from_dag_model<'py>(
    timetable: &Bound<'py, PyAny>,
    dag_model: &Bound<'py, PyAny>,
) -> PyResult<Py<PyAny>> {
    let py = timetable.py();
    let dag = py.import("airflow.models.dag")?;
    let run_after = _coerce_datetime(dag_model.getattr("next_dagrun_create_after")?)?;
    if run_after.is_none() {
        return Ok(py.None());
    }
    let interval = dag.call_method1("get_next_data_interval", (timetable, dag_model))?;
    let date = _coerce_datetime(dag_model.getattr("next_dagrun_partition_date")?)?;
    let key = dag_model.getattr("next_dagrun_partition_key")?;
    Ok(dag_run_info(run_after, interval, date, key)?.unbind())
}

#[pyfunction(signature = (timetable, *, dag_run))]
fn _run_info_from_dag_run<'py>(
    timetable: &Bound<'py, PyAny>,
    dag_run: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let dag = timetable.py().import("airflow.models.dag")?;
    let run_after = _coerce_datetime(dag_run.getattr("run_after")?)?;
    let interval = dag.call_method1("get_run_data_interval", (timetable, dag_run))?;
    let date = _coerce_datetime(dag_run.getattr("partition_date")?)?;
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
