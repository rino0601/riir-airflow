use std::sync::OnceLock;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyInt, PyList, PyModule, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.timetables.trigger";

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
    let attrs_mod = py.import("attrs")?;
    let datetime = py.import("datetime")?;
    let timedelta = datetime.getattr("timedelta")?;
    let default_timedelta = timedelta.call0()?;
    let define = attrs_mod.getattr("define")?;
    let field = attrs_mod.getattr("field")?;
    let partialmethod = py.import("functools")?.getattr("partialmethod")?;

    let base = py
        .import(crate::compat::python::sdk::bases::timetable::MODULE_PATH)?
        .getattr("BaseTimetable")?;
    let cron_mixin = py
        .import("airflow.sdk.definitions.timetables._cron")?
        .getattr("CronMixin")?;
    let delta_mixin = py
        .import("airflow.sdk.definitions.timetables._delta")?
        .getattr("DeltaMixin")?;
    let type_ctor = py.get_type::<PyType>();

    // DeltaTriggerTimetable
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item(
        "__doc__",
        "Trigger runs at a fixed delta, with an independent data interval.",
    )?;
    let kw = PyDict::new(py);
    kw.set_item("kw_only", true)?;
    kw.set_item("default", default_timedelta.clone())?;
    ns.set_item("interval", field.call((), Some(&kw))?)?;
    let delta_cls = type_ctor.call1(("DeltaTriggerTimetable", (delta_mixin, base.clone()), ns))?;
    let delta_cls = define.call1((delta_cls,))?;
    module.add("DeltaTriggerTimetable", &delta_cls)?;

    // CronTriggerTimetable
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item(
        "__doc__",
        "Trigger runs on a cron schedule, with an independent data interval.\n\n    Without a start time or prior runs, run_immediately selects the first run.\n    False waits for the next cron time and True uses the most recent cron time.\n    A timedelta allows the most recent cron time within that lookback window.\n    None uses 10 percent of the time between adjacent cron times.\n    ",
    )?;
    let kw = PyDict::new(py);
    kw.set_item("kw_only", true)?;
    kw.set_item("default", default_timedelta.clone())?;
    ns.set_item("interval", field.call((), Some(&kw))?)?;
    let kw = PyDict::new(py);
    kw.set_item("kw_only", true)?;
    kw.set_item("default", false)?;
    ns.set_item("run_immediately", field.call((), Some(&kw))?)?;
    let cron_cls = type_ctor.call1(("CronTriggerTimetable", (cron_mixin, base.clone()), ns))?;
    let cron_cls = define.call1((cron_cls,))?;
    module.add("CronTriggerTimetable", &cron_cls)?;

    // MultipleCronTriggerTimetable
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item(
        "__doc__",
        "Trigger at most one run at each time selected by any of the crons.",
    )?;
    let annotations = PyDict::new(py);
    let list_type = py.import("builtins")?.getattr("list")?;
    let cron_list_type = list_type.call_method1("__class_getitem__", (&cron_cls,))?;
    annotations.set_item("timetables", cron_list_type)?;
    ns.set_item("__annotations__", annotations)?;
    ns.set_item("timetables", field.call0()?)?;
    let init_kw = PyDict::new(py);
    init_kw.set_item("interval", &default_timedelta)?;
    init_kw.set_item("run_immediately", false)?;
    let init = partialmethod.call(
        (wrap_pyfunction!(_multiple_cron_init, module)?, &cron_cls),
        Some(&init_kw),
    )?;
    ns.set_item("__init__", init)?;
    let multi_cls = type_ctor.call1(("MultipleCronTriggerTimetable", (base.clone(),), ns))?;
    let define_kw = PyDict::new(py);
    define_kw.set_item("init", false)?;
    let multi_cls = define.call((multi_cls,), Some(&define_kw))?;
    module.add("MultipleCronTriggerTimetable", &multi_cls)?;

    // CronPartitionTimetable
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item(
        "__doc__",
        "Trigger runs for partition keys derived from a cron schedule.\n\n    A positive run_offset moves the partition date ahead by that many cron\n    intervals. A negative offset moves it back. key_format formats that date.\n    ",
    )?;
    let kw = PyDict::new(py);
    kw.set_item("default", py.None())?;
    ns.set_item("run_offset", field.call((), Some(&kw))?)?;
    let kw = PyDict::new(py);
    kw.set_item("default", "%Y-%m-%dT%H:%M:%S")?;
    ns.set_item("key_format", field.call((), Some(&kw))?)?;
    let init_kw = PyDict::new(py);
    init_kw.set_item("run_offset", py.None())?;
    init_kw.set_item("run_immediately", false)?;
    init_kw.set_item("key_format", "%Y-%m-%dT%H:%M:%S")?;
    let init = partialmethod.call(
        (wrap_pyfunction!(_cron_partition_init, module)?,),
        Some(&init_kw),
    )?;
    ns.set_item("__init__", init)?;
    let part_cls = type_ctor.call1(("CronPartitionTimetable", (&cron_cls,), ns))?;
    let define_kw = PyDict::new(py);
    define_kw.set_item("init", false)?;
    let part_cls = define.call((part_cls,), Some(&define_kw))?;
    module.add("CronPartitionTimetable", &part_cls)?;

    Ok(())
}

#[pyfunction]
#[pyo3(signature = (slf, timetable_class, *crons, timezone, interval, run_immediately))]
fn _multiple_cron_init(
    slf: &Bound<'_, PyAny>,
    timetable_class: &Bound<'_, PyAny>,
    crons: &Bound<'_, PyTuple>,
    timezone: &Bound<'_, PyAny>,
    interval: &Bound<'_, PyAny>,
    run_immediately: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let timetables = _cron_timetables(timetable_class, crons, timezone, interval, run_immediately)?;
    slf.call_method1("__attrs_init__", (timetables,))?;
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (slf, cron, *, timezone, run_offset, run_immediately, key_format))]
fn _cron_partition_init(
    slf: &Bound<'_, PyAny>,
    cron: &Bound<'_, PyAny>,
    timezone: &Bound<'_, PyAny>,
    run_offset: &Bound<'_, PyAny>,
    run_immediately: &Bound<'_, PyAny>,
    key_format: &str,
) -> PyResult<()> {
    let py = slf.py();
    _validate_run_offset(run_offset)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("timezone", timezone)?;
    kwargs.set_item("run_offset", run_offset)?;
    kwargs.set_item("run_immediately", run_immediately)?;
    kwargs.set_item("key_format", key_format)?;
    slf.call_method("__attrs_init__", (cron,), Some(&kwargs))?;
    Ok(())
}

#[pyfunction]
fn _cron_timetables<'py>(
    timetable_class: &Bound<'py, PyAny>,
    crons: &Bound<'py, PyTuple>,
    timezone: &Bound<'py, PyAny>,
    interval: &Bound<'py, PyAny>,
    run_immediately: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyList>> {
    if crons.is_empty() {
        return Err(PyValueError::new_err("cron expression required"));
    }
    let py = crons.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("interval", interval)?;
    kwargs.set_item("run_immediately", run_immediately)?;
    let timetables = PyList::empty(py);
    for cron in crons {
        timetables.append(timetable_class.call((cron, timezone), Some(&kwargs))?)?;
    }
    Ok(timetables)
}

#[pyfunction]
fn _validate_run_offset(run_offset: &Bound<'_, PyAny>) -> PyResult<()> {
    if run_offset.is_none() || run_offset.is_instance(&run_offset.py().get_type::<PyInt>())? {
        return Ok(());
    }
    Err(PyValueError::new_err(
        "Run offset other than integer not supported yet.",
    ))
}
