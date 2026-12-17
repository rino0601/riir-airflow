use std::sync::OnceLock;

use pyo3::IntoPyObjectExt;
use pyo3::prelude::*;
use pyo3::types::{IntoPyDict, PyDict, PyModule, PyTuple, PyType};

use crate::compat::python::sdk::types::native_method;

pub const MODULE_PATH: &str = "airflow.sdk.definitions.timetables.assets";
const ASSET_MODULE: &str = "airflow.sdk.definitions.asset";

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
    let attrs = py.import("attrs")?;
    let define = attrs.getattr("define")?;
    let field = attrs.getattr("field")?;
    let base = py
        .import(crate::compat::python::sdk::bases::timetable::MODULE_PATH)?
        .getattr("BaseTimetable")?;
    let identity_mapper = py
        .import("airflow.sdk.definitions.partition_mappers.identity")?
        .getattr("IdentityMapper")?;
    let type_ctor = py.get_type::<PyType>();

    let batching = PyDict::new(py);
    batching.set_item("kw_only", true)?;
    batching.set_item(
        "default",
        attrs
            .getattr("Factory")?
            .call1((wrap_pyfunction!(_default_batch_asset_events, module)?, true))?,
    )?;
    let asset = PyDict::new(py);
    asset.set_item("alias", "assets")?;

    let ns = namespace(
        py,
        "Schedule a Dag when its asset condition is satisfied.\n\n\
         The `assets` argument supplies the asset expression. The default for\n\
         `batch_asset_events` comes from the scheduler setting. AND conditions\n\
         and partition rollups require batching and enable it by default.",
        &[
            ("asset_condition", "BaseAsset"),
            ("batch_asset_events", "bool"),
        ],
    )?;
    ns.set_item("asset_triggered", true)?;
    ns.set_item("asset_condition", field.call((), Some(&asset))?)?;
    ns.set_item("batch_asset_events", field.call((), Some(&batching))?)?;
    ns.set_item(
        "get_batching_requirement",
        timetable_method(
            module,
            "AssetTriggeredTimetable.get_batching_requirement",
            "str | None",
            Some("Return why this timetable requires batching, if it does."),
            wrap_pyfunction!(_asset_batching_requirement, module)?.into_any(),
        )?,
    )?;
    ns.set_item(
        "validate",
        timetable_method(
            module,
            "AssetTriggeredTimetable.validate",
            "None",
            None,
            wrap_pyfunction!(_validate, module)?.into_any(),
        )?,
    )?;
    let triggered =
        define.call1((type_ctor.call1(("AssetTriggeredTimetable", (&base,), ns))?,))?;
    module.add("AssetTriggeredTimetable", &triggered)?;

    let ns = namespace(
        py,
        "Schedule a Dag from partitioned asset events.",
        &[
            (
                "partition_mapper_config",
                "dict[BaseAsset, PartitionMapper]",
            ),
            ("default_partition_mapper", "PartitionMapper"),
            ("batch_asset_events", "bool"),
        ],
    )?;
    let mapper = PyDict::new(py);
    mapper.set_item("factory", py.get_type::<PyDict>())?;
    ns.set_item("partition_mapper_config", field.call((), Some(&mapper))?)?;
    ns.set_item("default_partition_mapper", identity_mapper.call0()?)?;
    // The batching factory runs after both mapper fields are initialized.
    ns.set_item("batch_asset_events", field.call((), Some(&batching))?)?;
    // The cell anchors super() to the final slotted class returned by attrs.
    let class_cell = py.import("types")?.getattr("CellType")?.call0()?;
    ns.set_item(
        "get_batching_requirement",
        timetable_method(
            module,
            "PartitionedAssetTimetable.get_batching_requirement",
            "str | None",
            None,
            py.import("functools")?.call_method1(
                "partial",
                (
                    wrap_pyfunction!(_get_partitioned_batching_requirement, module)?,
                    &class_cell,
                ),
            )?,
        )?,
    )?;
    let partitioned =
        define.call1((type_ctor.call1(("PartitionedAssetTimetable", (&triggered,), ns))?,))?;
    class_cell.setattr("cell_contents", &partitioned)?;
    module.add("PartitionedAssetTimetable", partitioned)?;

    let ns = namespace(
        py,
        "Mark a timetable whose partition keys are determined at runtime.",
        &[],
    )?;
    ns.set_item("can_be_scheduled", false)?;
    ns.set_item("partitioned_at_runtime", true)?;
    module.add(
        "PartitionedAtRuntime",
        type_ctor.call1(("PartitionedAtRuntime", (&base,), ns))?,
    )?;

    asset.set_item("converter", wrap_pyfunction!(_coerce_assets, module)?)?;
    let keyword_only = PyDict::new(py);
    keyword_only.set_item("kw_only", true)?;
    let ns = namespace(
        py,
        "Schedule a Dag when its asset condition or time schedule is satisfied.",
        &[
            ("asset_condition", "BaseAsset"),
            ("timetable", "BaseTimetable"),
            ("batch_asset_events", "bool"),
        ],
    )?;
    ns.set_item("asset_condition", field.call((), Some(&asset))?)?;
    ns.set_item("batch_asset_events", field.call((), Some(&batching))?)?;
    ns.set_item(
        "__attrs_post_init__",
        timetable_method(
            module,
            "AssetOrTimeSchedule.__attrs_post_init__",
            "None",
            None,
            wrap_pyfunction!(_copy_schedule_limits, module)?.into_any(),
        )?,
    )?;
    let either = type_ctor.call1(("AssetOrTimeSchedule", (&triggered,), ns))?;
    module.add(
        "AssetOrTimeSchedule",
        define.call((either,), Some(&keyword_only))?,
    )?;

    let ns = namespace(
        py,
        "Gate a time-based schedule on an asset condition.",
        &[
            ("asset_condition", "BaseAsset"),
            ("timetable", "BaseTimetable"),
        ],
    )?;
    ns.set_item("asset_gated", true)?;
    ns.set_item("asset_condition", field.call((), Some(&asset))?)?;
    let property = py.import("builtins")?.getattr("property")?;
    ns.set_item(
        "active_runs_limit",
        property.call1((timetable_method(
            module,
            "AssetAndTimeSchedule.active_runs_limit",
            "int | None",
            None,
            wrap_pyfunction!(_active_runs_limit, module)?.into_any(),
        )?,))?,
    )?;
    ns.set_item(
        "can_be_scheduled",
        property.call1((timetable_method(
            module,
            "AssetAndTimeSchedule.can_be_scheduled",
            "bool",
            None,
            wrap_pyfunction!(_can_be_scheduled, module)?.into_any(),
        )?,))?,
    )?;
    let gated = type_ctor.call1(("AssetAndTimeSchedule", (&base,), ns))?;
    module.add(
        "AssetAndTimeSchedule",
        define.call((gated,), Some(&keyword_only))?,
    )?;

    module.add("BaseTimetable", base)?;
    module.add("BaseAsset", py.import(ASSET_MODULE)?.getattr("BaseAsset")?)?;
    module.add("IdentityMapper", identity_mapper)?;
    Ok(())
}

fn namespace<'py>(
    py: Python<'py>,
    doc: &str,
    fields: &[(&str, &str)],
) -> PyResult<Bound<'py, PyDict>> {
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item("__doc__", doc)?;
    if !fields.is_empty() {
        ns.set_item("__annotations__", fields.into_py_dict(py)?)?;
    }
    Ok(ns)
}

fn timetable_method<'py>(
    module: &Bound<'py, PyModule>,
    qualname: &str,
    return_type: &str,
    doc: Option<&str>,
    function: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let inspect = py.import("inspect")?;
    let parameter = inspect.getattr("Parameter")?;
    let receiver = parameter.call1(("self", parameter.getattr("POSITIONAL_OR_KEYWORD")?))?;
    let options = [("return_annotation", return_type)].into_py_dict(py)?;
    let signature = inspect
        .getattr("Signature")?
        .call(((receiver,),), Some(&options))?;
    let method = native_method(&signature, Some(function))?;
    let name = qualname.rsplit('.').next().expect("method has a name");
    method.setattr("__name__", name)?;
    method.setattr("__qualname__", qualname)?;
    method.setattr("__module__", MODULE_PATH)?;
    method.setattr("__globals__", module.dict())?;
    method.setattr(
        "__annotations__",
        [("return", return_type)].into_py_dict(py)?,
    )?;
    method.setattr("__doc__", doc)?;
    Ok(method)
}

#[pyfunction]
fn _get_partitioned_batching_requirement<'py>(
    class_cell: &Bound<'py, PyAny>,
    timetable: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = timetable.py();
    if let Some(reason) = _partition_batching_requirement(timetable)? {
        return reason.into_bound_py_any(py);
    }
    py.import("builtins")?
        .getattr("super")?
        .call1((class_cell.getattr("cell_contents")?, timetable))?
        .call_method0("get_batching_requirement")
}

#[pyfunction]
fn _active_runs_limit<'py>(timetable: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    timetable.getattr("timetable")?.getattr("active_runs_limit")
}

#[pyfunction]
fn _can_be_scheduled<'py>(timetable: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    timetable.getattr("timetable")?.getattr("can_be_scheduled")
}

#[pyfunction]
fn _default_batch_asset_events(timetable: &Bound<'_, PyAny>) -> PyResult<bool> {
    let py = timetable.py();
    let conf = py.import("airflow.sdk.configuration")?.getattr("conf")?;
    let options = PyDict::new(py);
    options.set_item("fallback", false)?;
    Ok(conf
        .call_method(
            "getboolean",
            ("scheduler", "batch_asset_events"),
            Some(&options),
        )?
        .is_truthy()?
        || !timetable
            .call_method0("get_batching_requirement")?
            .is_none())
}

#[pyfunction]
fn _asset_batching_requirement(timetable: &Bound<'_, PyAny>) -> PyResult<Option<&'static str>> {
    Ok(timetable
        .getattr("asset_condition")?
        .getattr("requires_batching")?
        .is_truthy()?
        .then_some("Asset AND conditions require batch_asset_events=True"))
}

fn _partition_batching_requirement(timetable: &Bound<'_, PyAny>) -> PyResult<Option<&'static str>> {
    let default = timetable.getattr("default_partition_mapper")?;
    let mut mappers = vec![default];
    for mapper in timetable
        .getattr("partition_mapper_config")?
        .call_method0("values")?
        .try_iter()?
    {
        mappers.push(mapper?);
    }
    for mapper in mappers {
        if mapper.getattr("is_rollup")?.is_truthy()? {
            return Ok(Some("Partition rollups require batch_asset_events=True"));
        }
    }
    Ok(None)
}

#[pyfunction]
fn _validate(timetable: &Bound<'_, PyAny>) -> PyResult<()> {
    if !timetable.getattr("batch_asset_events")?.is_truthy()? {
        let reason = timetable.call_method0("get_batching_requirement")?;
        if reason.is_truthy()? {
            let exception = timetable
                .py()
                .import("airflow.sdk.exceptions")?
                .getattr("AirflowTimetableInvalid")?;
            return Err(PyErr::from_value(exception.call1((reason,))?));
        }
    }
    Ok(())
}

#[pyfunction]
fn _coerce_assets<'py>(assets: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = assets.py();
    let asset_module = py.import(ASSET_MODULE)?;
    if assets.is_instance(&asset_module.getattr("BaseAsset")?)? {
        return Ok(assets.clone());
    }
    let args = py.get_type::<PyTuple>().call1((assets,))?;
    asset_module
        .getattr("AssetAll")?
        .call1(args.cast::<PyTuple>()?)
}

#[pyfunction]
fn _copy_schedule_limits(timetable: &Bound<'_, PyAny>) -> PyResult<()> {
    let wrapped = timetable.getattr("timetable")?;
    timetable.setattr("active_runs_limit", wrapped.getattr("active_runs_limit")?)?;
    timetable.setattr(
        "can_be_scheduled",
        timetable
            .getattr("timetable")?
            .getattr("can_be_scheduled")?,
    )
}
