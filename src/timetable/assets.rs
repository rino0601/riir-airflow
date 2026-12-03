use std::sync::OnceLock;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyModule, PyTuple};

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
    module.add_function(wrap_pyfunction!(_default_batch_asset_events, module)?)?;
    module.add_function(wrap_pyfunction!(_asset_batching_requirement, module)?)?;
    module.add_function(wrap_pyfunction!(_partition_batching_requirement, module)?)?;
    module.add_function(wrap_pyfunction!(_validate, module)?)?;
    module.add_function(wrap_pyfunction!(_coerce_assets, module)?)?;
    module.add_function(wrap_pyfunction!(_copy_schedule_limits, module)?)?;

    // attrs supplies the Python layout and descriptors used by SDK subclasses.
    let source = std::ffi::CString::new(include_str!("asset_types.py"))
        .expect("Python class source has no NUL");
    module
        .py()
        .run(source.as_c_str(), Some(&module.dict()), None)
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
fn _asset_batching_requirement(condition: &Bound<'_, PyAny>) -> PyResult<Option<&'static str>> {
    Ok(condition
        .getattr("requires_batching")?
        .is_truthy()?
        .then_some("Asset AND conditions require batch_asset_events=True"))
}

#[pyfunction]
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
