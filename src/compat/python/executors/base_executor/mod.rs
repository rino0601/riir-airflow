mod dispatch;
mod events;
mod runtime;

use pyo3::exceptions::{PyNotImplementedError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFrozenSet, PyList, PyModule, PySet, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.executors.base_executor";
const WORKLOADS: &str = "airflow.executors.workloads";

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add(
        "__doc__",
        "Base class and configuration for Airflow executors.",
    )?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

fn attr<'py>(py: Python<'py>, module: &str, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import(module)?.getattr(name)
}

fn config(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    attr(py, "airflow.configuration", "conf")
}

fn workload_type<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    attr(py, WORKLOADS, "WorkloadType")?.getattr(name)
}

fn exported<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    attr(py, MODULE_PATH, name)
}

fn super_base<'py>(target: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = target.py();
    attr(py, "builtins", "super")?.call1((exported(py, "BaseExecutor")?, target))
}

fn namespace(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    Ok(ns)
}

fn define_class<'py>(
    module: &Bound<'py, PyModule>,
    name: &str,
    bases: Bound<'py, PyTuple>,
    ns: Bound<'py, PyDict>,
) -> PyResult<()> {
    module.add(
        name,
        module.py().get_type::<PyType>().call1((name, bases, ns))?,
    )
}

macro_rules! methods {
    ($ns:expr, $binding:expr, $($name:ident),+ $(,)?) => {{
        let ns = &$ns;
        let binding = &$binding;
        $(ns.set_item(stringify!($name), binding.call1((wrap_pyfunction!($name, ns.py())?,))?)?;)+
    }};
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    use dispatch::*;
    use events::*;
    use runtime::*;
    let py = module.py();
    let builtins = py.import("builtins")?;
    let functools = py.import("functools")?;
    let method = functools.getattr("partialmethod")?;
    let property = builtins.getattr("property")?;
    let parallelism = config(py)?.call_method1("getint", ("core", "PARALLELISM"))?;
    module.add("PARALLELISM", parallelism)?;
    // DAG.test(use_executor=True) imports the loader through this module.
    module.add(
        "ExecutorLoader",
        attr(py, "airflow.executors.executor_loader", "ExecutorLoader")?,
    )?;
    module.add_function(wrap_pyfunction!(get_execution_api_server_url, module)?)?;
    register_supporting_classes(module)?;

    // A Python heap type keeps LoggingMixin's MRO and the dynamic attributes
    // that executor providers share with the scheduler. Its methods are native.
    let ns = namespace(py)?;
    ns.set_item("__doc__", "Base class for concrete Airflow executors.")?;
    ns.set_item(
        "supported_workload_types",
        PyFrozenSet::new(py, [workload_type(py, "EXECUTE_TASK")?])?,
    )?;
    ns.set_item("_legacy_warned", PySet::empty(py)?)?;
    for flag in [
        "supports_ad_hoc_ti_run",
        "supports_multi_team",
        "supports_task_instance_uuid",
        "is_local",
        "pre_assigns_external_executor_id",
        "serve_logs",
    ] {
        ns.set_item(flag, false)?;
    }
    ns.set_item("is_production", true)?;
    ns.set_item("sentry_integration", "")?;
    for name in ["job_id", "name", "callback_sink"] {
        ns.set_item(name, py.None())?;
    }
    for (flag, kind) in [
        ("supports_callbacks", "EXECUTE_CALLBACK"),
        ("supports_connection_test", "TEST_CONNECTION"),
    ] {
        ns.set_item(flag, Py::new(py, LegacyWorkloadFlag::new(flag, kind))?)?;
    }
    methods!(
        ns,
        method,
        __init__,
        __repr__,
        start,
        _register_task,
        queue_workload,
        _get_workloads_to_schedule,
        _process_workloads,
        has_task,
        sync,
        heartbeat,
        fail_connection_test,
        _get_metric_name,
        _emit_metrics,
        trigger_workloads,
        trigger_tasks,
        order_queued_tasks_by_priority,
        change_state,
        fail,
        success,
        queued,
        running_state,
        get_event_buffer,
        _drain_events_with_task_ids,
        log_task_event,
        get_task_log,
        get_streaming_task_log,
        end,
        terminate,
        revoke_task,
        try_adopt_task_instances,
        debug_dump,
        send_callback,
        _set_workload_type_supported
    );
    methods!(
        ns,
        builtins.getattr("classmethod")?,
        __init_subclass__,
        _warn_legacy_property,
        get_task_key,
        get_workload_key,
        _get_parser
    );
    methods!(
        ns,
        builtins.getattr("staticmethod")?,
        get_cli_commands,
        run_workload
    );
    methods!(ns, property, slots_available, slots_occupied);
    methods!(ns, functools.getattr("cached_property")?, jwt_generator);
    ns.set_item(
        "queued_tasks",
        property.call1((
            wrap_pyfunction!(queued_tasks, py)?,
            wrap_pyfunction!(set_queued_tasks, py)?,
        ))?,
    )?;
    ns.set_item(
        "queued_callbacks",
        property.call1((
            wrap_pyfunction!(queued_callbacks, py)?,
            wrap_pyfunction!(set_queued_callbacks, py)?,
        ))?,
    )?;
    define_class(
        module,
        "BaseExecutor",
        PyTuple::new(
            py,
            [attr(py, "airflow.utils.log.logging_mixin", "LoggingMixin")?],
        )?,
        ns,
    )
}

#[pyfunction]
#[pyo3(signature = (slf, parallelism=None, team_name=None))]
fn __init__(
    slf: &Bound<'_, PyAny>,
    parallelism: Option<i64>,
    team_name: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let py = slf.py();
    let cfg = config(py)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item(
        "factory",
        attr(
            py,
            "airflow.observability.metrics.stats_utils",
            "get_stats_factory",
        )?
        .call0()?,
    )?;
    kwargs.set_item(
        "export_legacy_names",
        cfg.call_method1("getboolean", ("metrics", "legacy_names_on"))?,
    )?;
    attr(py, "airflow._shared.observability.metrics", "stats")?.call_method(
        "initialize",
        (),
        Some(&kwargs),
    )?;
    super_base(slf)?.call_method0("__init__")?;
    attr(py, "airflow.api_fastapi.auth.tokens", "get_signing_args")?.call0()?;
    let parallelism = match parallelism {
        Some(value) => value,
        None => exported(py, "PARALLELISM")?.extract()?,
    };
    if parallelism <= 0 {
        return Err(PyValueError::new_err("parallelism is set to 0 or lower"));
    }
    slf.setattr("parallelism", parallelism)?;
    slf.setattr("team_name", team_name)?;
    let collections = py.import("collections")?;
    let defaultdict = collections.getattr("defaultdict")?;
    slf.setattr(
        "executor_queues",
        defaultdict.call1((py.get_type::<PyDict>(),))?,
    )?;
    slf.setattr("running", PySet::empty(py)?)?;
    slf.setattr("event_buffer", PyDict::new(py))?;
    slf.setattr("_task_coordinates", PyDict::new(py))?;
    slf.setattr("_task_event_logs", collections.getattr("deque")?.call0()?)?;
    slf.setattr("conf", exported(py, "ExecutorConf")?.call1((team_name,))?)?;
    slf.setattr(
        "attempts",
        defaultdict.call1((exported(py, "RunningRetryAttemptType")?,))?,
    )
}

#[pyfunction]
fn __repr__(slf: &Bound<'_, PyAny>) -> PyResult<String> {
    let name = slf.get_type().name()?;
    let parallelism = slf.getattr("parallelism")?;
    let team = slf.getattr("team_name")?;
    let suffix = if team.is_truthy()? {
        format!(", team_name={}", team.repr()?)
    } else {
        String::new()
    };
    Ok(format!("{name}(parallelism={parallelism}{suffix})"))
}

#[pyfunction]
fn start(_slf: &Bound<'_, PyAny>) {}

#[pyfunction]
fn sync(_slf: &Bound<'_, PyAny>) {}

#[pyfunction]
fn end(_slf: &Bound<'_, PyAny>) -> PyResult<()> {
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction]
fn terminate(_slf: &Bound<'_, PyAny>) -> PyResult<()> {
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction]
#[pyo3(signature = (_slf, *, ti))]
fn revoke_task(_slf: &Bound<'_, PyAny>, ti: &Bound<'_, PyAny>) -> PyResult<()> {
    let _ = ti;
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction]
fn try_adopt_task_instances<'py>(
    _slf: &Bound<'py, PyAny>,
    tis: Bound<'py, PyAny>,
) -> Bound<'py, PyAny> {
    tis
}

#[pyfunction]
fn get_task_log<'py>(
    slf: &Bound<'py, PyAny>,
    ti: &Bound<'py, PyAny>,
    try_number: &Bound<'py, PyAny>,
) -> (Bound<'py, PyList>, Bound<'py, PyList>) {
    let _ = (ti, try_number);
    (PyList::empty(slf.py()), PyList::empty(slf.py()))
}

#[pyfunction]
fn get_streaming_task_log(
    _slf: &Bound<'_, PyAny>,
    ti: &Bound<'_, PyAny>,
    try_number: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let _ = (ti, try_number);
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction]
fn get_cli_commands(py: Python<'_>) -> Bound<'_, PyList> {
    PyList::empty(py)
}

#[pyfunction]
fn _get_parser<'py>(cls: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = cls.py();
    let cli_parser = py.import("airflow.cli.cli_parser")?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("prog", "airflow")?;
    kwargs.set_item(
        "formatter_class",
        cli_parser.getattr("AirflowHelpFormatter")?,
    )?;
    let parser =
        attr(py, "airflow.cli.cli_config", "DefaultHelpParser")?.call((), Some(&kwargs))?;
    kwargs.clear();
    kwargs.set_item("dest", "subcommand")?;
    kwargs.set_item("metavar", "GROUP_OR_COMMAND")?;
    let subparsers = parser.call_method("add_subparsers", (), Some(&kwargs))?;
    let add_command = cli_parser.getattr("_add_command")?;
    for command in cls.call_method0("get_cli_commands")?.try_iter()? {
        add_command.call1((&subparsers, command?))?;
    }
    Ok(parser)
}

#[pyfunction]
fn send_callback(slf: &Bound<'_, PyAny>, request: &Bound<'_, PyAny>) -> PyResult<()> {
    let sink = slf.getattr("callback_sink")?;
    if !sink.is_truthy()? {
        return Err(PyValueError::new_err("Callback sink is not ready."));
    }
    sink.call_method1("send", (request,))?;
    Ok(())
}
