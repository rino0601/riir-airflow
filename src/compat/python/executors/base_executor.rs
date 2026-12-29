use pyo3::exceptions::{
    PyAttributeError, PyKeyError, PyNotImplementedError, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyFrozenSet, PyList, PyModule, PySet, PyTuple, PyType};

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
    let py = module.py();
    let builtins = py.import("builtins")?;
    let functools = py.import("functools")?;
    let method = functools.getattr("partialmethod")?;
    let property = builtins.getattr("property")?;
    module.add_function(wrap_pyfunction!(__getattr__, module)?)?;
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

#[pyfunction]
fn queue_workload(
    slf: &Bound<'_, PyAny>,
    workload: &Bound<'_, PyAny>,
    session: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let _ = session;
    let kind = workload.getattr("type")?;
    if !slf.getattr("supported_workload_types")?.contains(&kind)? {
        return Err(PyNotImplementedError::new_err(format!(
            "{} does not support {} workloads. Add WorkloadType.{} to supported_workload_types and implement handling in _process_workloads().",
            slf.get_type().name()?,
            kind.getattr("value")?,
            kind.getattr("name")?,
        )));
    }
    if workload.is_instance(&attr(slf.py(), WORKLOADS, "ExecuteTask")?)? {
        slf.call_method1("_register_task", (workload.getattr("ti")?,))?;
    }
    let key = slf.call_method1("get_workload_key", (workload,))?;
    slf.getattr("executor_queues")?
        .get_item(kind)?
        .set_item(key, workload)
}

#[pyfunction]
fn _get_workloads_to_schedule<'py>(
    slf: &Bound<'py, PyAny>,
    open_slots: isize,
) -> PyResult<Bound<'py, PyList>> {
    let py = slf.py();
    let priorities = attr(py, WORKLOADS, "WORKLOAD_TYPE_PRIORITY")?;
    let fallback = priorities.len()?;
    let mut pending = Vec::new();
    for queue in slf
        .getattr("executor_queues")?
        .call_method0("values")?
        .try_iter()?
    {
        for item in queue?.call_method0("items")?.try_iter()? {
            let item = item?;
            let workload = item.get_item(1)?;
            let rank: i64 = priorities
                .call_method1("get", (workload.getattr("type")?, fallback))?
                .extract()?;
            let sort_key: i64 = workload.getattr("sort_key")?.extract()?;
            pending.push(((rank, sort_key), item));
        }
    }
    pending.sort_by_key(|(priority, _)| *priority);
    PyList::new(
        py,
        pending
            .into_iter()
            .take(open_slots.max(0) as usize)
            .map(|(_, item)| item),
    )
}

fn queued_count(slf: &Bound<'_, PyAny>) -> PyResult<isize> {
    slf.getattr("executor_queues")?
        .call_method0("values")?
        .try_iter()?
        .try_fold(0, |total, queue| Ok(total + queue?.len()? as isize))
}

fn execution_slots(slf: &Bound<'_, PyAny>, running: isize) -> PyResult<isize> {
    Ok(slf.getattr("parallelism")?.extract::<isize>()? - running)
}

#[pyfunction]
fn slots_occupied(slf: &Bound<'_, PyAny>) -> PyResult<isize> {
    Ok(slf.getattr("running")?.len()? as isize + queued_count(slf)?)
}

#[pyfunction]
fn slots_available(slf: &Bound<'_, PyAny>) -> PyResult<isize> {
    execution_slots(slf, slf.getattr("slots_occupied")?.extract()?)
}

#[pyfunction]
fn heartbeat(slf: &Bound<'_, PyAny>) -> PyResult<()> {
    let running = slf.getattr("running")?.len()? as isize;
    let slots = execution_slots(slf, running)?;
    slf.call_method1("_emit_metrics", (slots, running, queued_count(slf)?))?;
    slf.call_method1("trigger_workloads", (slots,))?;
    slf.getattr("log")?
        .call_method1("debug", ("Calling the %s sync method", slf.get_type()))?;
    slf.call_method0("sync")?;
    Ok(())
}

#[pyfunction]
fn _process_workloads(slf: &Bound<'_, PyAny>, workload_items: &Bound<'_, PyAny>) -> PyResult<()> {
    let _ = workload_items;
    Err(PyNotImplementedError::new_err(format!(
        "{} must implement _process_workloads()",
        slf.get_type().name()?
    )))
}

#[pyfunction]
fn trigger_workloads(slf: &Bound<'_, PyAny>, open_slots: isize) -> PyResult<()> {
    let batch = PyList::empty(slf.py());
    let attempts = slf.getattr("attempts")?;
    for item in slf
        .call_method1("_get_workloads_to_schedule", (open_slots,))?
        .try_iter()?
    {
        let item = item?;
        let key = item.get_item(0)?;
        if attempts.contains(&key)? {
            attempts.del_item(key)?;
        }
        batch.append(item.get_item(1)?)?;
    }
    if !batch.is_empty() {
        slf.call_method1("_process_workloads", (batch,))?;
    }
    Ok(())
}

#[pyfunction]
fn trigger_tasks(slf: &Bound<'_, PyAny>, open_slots: isize) -> PyResult<()> {
    slf.call_method1(
        "_warn_legacy_property",
        (
            "trigger_tasks",
            "trigger_tasks is deprecated, use trigger_workloads instead.",
        ),
    )?;
    slf.call_method1("trigger_workloads", (open_slots,))?;
    Ok(())
}

#[pyfunction]
fn order_queued_tasks_by_priority<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    slf.call_method1(
        "_warn_legacy_property",
        (
            "order_queued_tasks_by_priority",
            "order_queued_tasks_by_priority is deprecated, use _get_workloads_to_schedule instead.",
        ),
    )?;
    let slots = execution_slots(slf, slf.getattr("running")?.len()? as isize)?;
    slf.call_method1("_get_workloads_to_schedule", (slots,))
}

#[pyfunction]
fn fail_connection_test(slf: &Bound<'_, PyAny>, key: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = slf.py();
    slf.getattr("executor_queues")?
        .get_item(workload_type(py, "TEST_CONNECTION")?)?
        .call_method1("pop", (key, py.None()))?;
    slf.getattr("running")?.call_method1("discard", (key,))?;
    Ok(())
}

fn legacy_queue<'py>(
    slf: &Bound<'py, PyAny>,
    name: &str,
    kind: &str,
) -> PyResult<Bound<'py, PyAny>> {
    slf.call_method1(
        "_warn_legacy_property",
        (
            name,
            format!("{name} is deprecated. Use executor_queues[WorkloadType.{kind}] instead."),
        ),
    )?;
    workload_type(slf.py(), kind)
}

#[pyfunction]
fn queued_tasks<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    slf.getattr("executor_queues")?
        .get_item(legacy_queue(slf, "queued_tasks", "EXECUTE_TASK")?)
}

#[pyfunction]
fn set_queued_tasks(slf: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    slf.getattr("executor_queues")?
        .set_item(legacy_queue(slf, "queued_tasks", "EXECUTE_TASK")?, value)
}

#[pyfunction]
fn queued_callbacks<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    slf.getattr("executor_queues")?.get_item(legacy_queue(
        slf,
        "queued_callbacks",
        "EXECUTE_CALLBACK",
    )?)
}

#[pyfunction]
fn set_queued_callbacks(slf: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    slf.getattr("executor_queues")?.set_item(
        legacy_queue(slf, "queued_callbacks", "EXECUTE_CALLBACK")?,
        value,
    )
}

#[pyfunction]
fn _get_metric_name<'py>(
    slf: &Bound<'py, PyAny>,
    metric_base_name: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let names = attr(py, "airflow.executors.executor_loader", "ExecutorLoader")?
        .call_method0("get_executor_names")?;
    if names.len()? > 1 {
        Ok(format!("{metric_base_name}.{}", slf.get_type().name()?)
            .into_pyobject(py)?
            .into_any())
    } else {
        Ok(metric_base_name.clone())
    }
}

#[pyfunction]
fn _emit_metrics(
    slf: &Bound<'_, PyAny>,
    open_slots: isize,
    num_running_tasks: isize,
    num_queued_tasks: isize,
) -> PyResult<()> {
    let py = slf.py();
    let name = slf.get_type().name()?;
    let log = slf.getattr("log")?;
    log.call_method1(
        "debug",
        (
            "%s running task instances for executor %s",
            num_running_tasks,
            &name,
        ),
    )?;
    log.call_method1(
        "debug",
        ("%s in queue for executor %s", num_queued_tasks, &name),
    )?;
    if open_slots == 0 {
        log.call_method1(
            "info",
            ("Executor parallelism limit reached. 0 open slots.",),
        )?;
    } else {
        log.call_method1(
            "debug",
            ("%s open slots for executor %s", open_slots, &name),
        )?;
    }
    let stats = attr(py, "airflow._shared.observability.metrics", "stats")?;
    let prune = attr(py, "airflow.utils.helpers", "prune_dict")?;
    for (metric, status, value) in [
        ("executor.open_slots", "open", open_slots),
        ("executor.queued_tasks", "queued", num_queued_tasks),
        ("executor.running_tasks", "running", num_running_tasks),
    ] {
        let tags = PyDict::new(py);
        tags.set_item("status", status)?;
        tags.set_item("executor_class_name", &name)?;
        tags.set_item("team_name", slf.getattr("team_name")?)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("value", value)?;
        kwargs.set_item("tags", prune.call1((tags,))?)?;
        stats.call_method(
            "gauge",
            (slf.call_method1("_get_metric_name", (metric,))?,),
            Some(&kwargs),
        )?;
    }
    Ok(())
}

fn repr_lines(items: &Bound<'_, PyAny>) -> PyResult<String> {
    let parts = items
        .try_iter()?
        .map(|item| Ok(item?.repr()?.to_str()?.to_owned()))
        .collect::<PyResult<Vec<_>>>()?;
    Ok(parts.join("\n\t"))
}

#[pyfunction]
fn debug_dump(slf: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = slf.py();
    let log = slf.getattr("log")?;
    let queues = slf.getattr("executor_queues")?;
    for kind in attr(py, WORKLOADS, "WorkloadType")?.try_iter()? {
        let kind = kind?;
        let queue = queues.call_method1("get", (&kind, PyDict::new(py)))?;
        log.call_method1(
            "info",
            (
                "executor.queued[%s] (%d)\n\t%s",
                kind,
                queue.len()?,
                repr_lines(&queue.call_method0("items")?)?,
            ),
        )?;
    }
    let running = slf.getattr("running")?;
    let events = slf.getattr("event_buffer")?;
    log.call_method1(
        "info",
        (
            "executor.running (%d)\n\t%s",
            running.len()?,
            repr_lines(&running)?,
        ),
    )?;
    log.call_method1(
        "info",
        (
            "executor.event_buffer (%d)\n\t%s",
            events.len()?,
            repr_lines(&events.call_method0("items")?)?,
        ),
    )?;
    Ok(())
}

const KEY_TYPES: &str = "airflow.executors.workloads.types";

fn uuid_type(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    attr(py, KEY_TYPES, "TaskInstanceUuid")
}

fn coordinate_type(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    attr(py, "airflow.models.taskinstancekey", "TaskInstanceKey")
}

#[pyfunction]
fn _register_task(slf: &Bound<'_, PyAny>, ti: &Bound<'_, PyAny>) -> PyResult<()> {
    let task_id = uuid_type(slf.py())?.call1((ti.getattr("id")?,))?;
    slf.getattr("_task_coordinates")?
        .set_item(task_id, ti.getattr("key")?)
}

#[pyfunction]
fn get_task_key<'py>(
    cls: &Bound<'py, PyAny>,
    ti: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if cls.getattr("supports_task_instance_uuid")?.is_truthy()? {
        return uuid_type(cls.py())?.call1((ti.getattr("id")?,));
    }
    ti.getattr("key")
}

#[pyfunction]
fn get_workload_key<'py>(
    cls: &Bound<'py, PyAny>,
    workload: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if workload.is_instance(&attr(cls.py(), WORKLOADS, "ExecuteTask")?)? {
        return cls.call_method1("get_task_key", (workload.getattr("ti")?,));
    }
    workload.getattr("key")
}

fn task_queue<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    slf.getattr("executor_queues")?
        .call_method1("get", (workload_type(py, "EXECUTE_TASK")?, PyDict::new(py)))
}

#[pyfunction]
fn has_task(slf: &Bound<'_, PyAny>, task_instance: &Bound<'_, PyAny>) -> PyResult<bool> {
    let py = slf.py();
    let queue = task_queue(slf)?;
    let key = slf.call_method1("get_task_key", (task_instance,))?;
    if key.is_instance(&coordinate_type(py)?)? {
        let task_id = uuid_type(py)?.call1((task_instance.getattr("id")?,))?;
        if slf
            .getattr("_task_coordinates")?
            .call_method1("get", (task_id,))?
            .ne(&key)?
        {
            return Ok(false);
        }
    }
    Ok(queue.contains(&key)? || slf.getattr("running")?.contains(&key)?)
}

#[pyfunction]
#[pyo3(signature = (slf, key, state, info=None, remove_running=true))]
fn change_state(
    slf: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    state: &Bound<'_, PyAny>,
    info: Option<&Bound<'_, PyAny>>,
    remove_running: bool,
) -> PyResult<()> {
    let log = slf.getattr("log")?;
    log.call_method1("debug", ("Changing state: %s", key))?;
    if remove_running {
        match slf.getattr("running")?.call_method1("remove", (key,)) {
            Ok(_) => {}
            Err(err) if err.is_instance_of::<PyKeyError>(slf.py()) => {
                log.call_method1("debug", ("Could not find key: %s", key))?;
            }
            Err(err) => return Err(err),
        }
    }
    let event = (state, info).into_pyobject(slf.py())?;
    slf.getattr("event_buffer")?.set_item(key, event)
}

fn report_state(
    slf: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    info: Option<&Bound<'_, PyAny>>,
    name: &str,
) -> PyResult<()> {
    let py = slf.py();
    let state = attr(py, KEY_TYPES, "state_class_for_key")?
        .call1((key,))?
        .getattr(name)?;
    let kwargs = PyDict::new(py);
    if name == "RUNNING" {
        kwargs.set_item("remove_running", false)?;
    }
    slf.call_method("change_state", (key, state, info), Some(&kwargs))?;
    Ok(())
}

macro_rules! state_methods {
    ($($name:ident => $state:literal),+ $(,)?) => {$(
        #[pyfunction]
        #[pyo3(signature = (slf, key, info=None))]
        fn $name(slf: &Bound<'_, PyAny>, key: &Bound<'_, PyAny>, info: Option<&Bound<'_, PyAny>>) -> PyResult<()> {
            report_state(slf, key, info, $state)
        }
    )+};
}
state_methods!(fail => "FAILED", success => "SUCCESS", queued => "QUEUED", running_state => "RUNNING");

#[pyfunction]
#[pyo3(signature = (slf, dag_ids=None))]
fn get_event_buffer<'py>(
    slf: &Bound<'py, PyAny>,
    dag_ids: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let coordinates = slf.getattr("_task_coordinates")?;
    let events = slf.getattr("event_buffer")?;
    let drained = if let Some(dag_ids) = dag_ids {
        let matching = PyDict::new(py);
        let uuid = uuid_type(py)?;
        let coordinate = coordinate_type(py)?;
        for key in PyList::new(
            py,
            events
                .call_method0("keys")?
                .try_iter()?
                .collect::<PyResult<Vec<_>>>()?,
        )? {
            let task_coordinates = if key.is_instance(&uuid)? {
                Some(coordinates.call_method1("get", (&key,))?)
            } else if key.is_instance(&coordinate)? {
                Some(key.clone())
            } else {
                None
            };
            let include = match task_coordinates {
                None => true,
                Some(value) => !value.is_none() && dag_ids.contains(value.getattr("dag_id")?)?,
            };
            if include {
                matching.set_item(&key, events.call_method1("pop", (&key,))?)?;
            }
        }
        matching.into_any()
    } else {
        slf.setattr("event_buffer", PyDict::new(py))?;
        events
    };
    let containers = [
        slf.getattr("running")?,
        task_queue(slf)?,
        slf.getattr("event_buffer")?,
    ];
    let captured = coordinates.call_method0("copy")?;
    for item in captured.call_method0("items")?.try_iter()? {
        let (id, key): (Bound<'_, PyAny>, Bound<'_, PyAny>) = item?.extract()?;
        if !is_tracked(&id, &containers)? && !is_tracked(&key, &containers)? {
            coordinates.del_item(id)?;
        }
    }
    Ok(drained)
}

fn is_tracked(key: &Bound<'_, PyAny>, containers: &[Bound<'_, PyAny>]) -> PyResult<bool> {
    for container in containers {
        if container.contains(key)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[pyfunction]
#[pyo3(signature = (slf, dag_ids=None))]
fn _drain_events_with_task_ids<'py>(
    slf: &Bound<'py, PyAny>,
    dag_ids: Option<&Bound<'py, PyAny>>,
) -> PyResult<(Bound<'py, PyDict>, Bound<'py, PyDict>)> {
    let py = slf.py();
    let captured = slf
        .getattr("_task_coordinates")?
        .call_method0("copy")?
        .cast_into::<PyDict>()?;
    let ids = PyDict::new(py);
    for (id, key) in captured.iter() {
        if ids.contains(&key)? {
            ids.set_item(key, py.None())?;
        } else {
            ids.set_item(key, id)?;
        }
    }
    let events = PyDict::new(py);
    let coordinates = PyDict::new(py);
    let coordinate_type = coordinate_type(py)?;
    let uuid_type = uuid_type(py)?;
    for item in slf
        .call_method1("get_event_buffer", (dag_ids,))?
        .call_method0("items")?
        .try_iter()?
    {
        let (key, value): (Bound<'_, PyAny>, Bound<'_, PyAny>) = item?.extract()?;
        if key.is_instance(&coordinate_type)? {
            if let Some(id) = ids.get_item(&key)?.filter(|id| !id.is_none()) {
                events.set_item(&id, value)?;
                coordinates.set_item(id, key)?;
            } else {
                slf.getattr("log")?.call_method1(
                    "warning",
                    (
                        "Discarding executor event without a unique captured task identity: %s",
                        key,
                    ),
                )?;
            }
        } else {
            events.set_item(&key, value)?;
            if key.is_instance(&uuid_type)? {
                if let Some(coordinate) = captured.get_item(&key)? {
                    coordinates.set_item(key, coordinate)?;
                }
            }
        }
    }
    Ok((events, coordinates))
}

#[pyfunction]
#[pyo3(signature = (slf, *, event, extra, ti_key))]
fn log_task_event(
    slf: &Bound<'_, PyAny>,
    event: &Bound<'_, PyAny>,
    extra: &Bound<'_, PyAny>,
    ti_key: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let py = slf.py();
    let (coordinates, id) = if ti_key.is_instance(&coordinate_type(py)?)? {
        (ti_key.clone(), py.None().into_bound(py))
    } else if ti_key.is_instance(&uuid_type(py)?)? {
        (
            slf.getattr("_task_coordinates")?
                .call_method1("get", (ti_key,))?,
            ti_key.getattr("id")?,
        )
    } else {
        slf.getattr("log")?.call_method1(
            "debug",
            (
                "Skipping log_task_event for callback key %s (event=%s)",
                ti_key,
                event,
            ),
        )?;
        return Ok(());
    };
    let kwargs = PyDict::new(py);
    kwargs.set_item("event", event)?;
    kwargs.set_item("task_instance_id", id)?;
    if coordinates.is_none() {
        kwargs.set_item("extra", format!("Task instance {ti_key}: {extra}"))?;
    } else {
        kwargs.set_item("extra", extra)?;
    }
    kwargs.set_item("task_instance", coordinates)?;
    let entry = attr(py, "airflow.models", "Log")?.call((), Some(&kwargs))?;
    slf.getattr("_task_event_logs")?
        .call_method1("append", (entry,))?;
    Ok(())
}

#[pyfunction]
fn register_queued_task<'py>(
    wrapped: &Bound<'py, PyAny>,
    instance: &Bound<'py, PyAny>,
    args: &Bound<'py, PyTuple>,
    kwargs: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    let workload = match kwargs.get_item("workload")? {
        Some(workload) => workload,
        None => args.get_item(0)?,
    };
    if workload.is_instance(&attr(wrapped.py(), WORKLOADS, "ExecuteTask")?)? {
        instance.call_method1("_register_task", (workload.getattr("ti")?,))?;
    }
    wrapped.call(args, Some(kwargs))
}

#[pyfunction]
fn register_adopted_tasks<'py>(
    wrapped: &Bound<'py, PyAny>,
    instance: &Bound<'py, PyAny>,
    args: &Bound<'py, PyTuple>,
    kwargs: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = wrapped.py();
    let tis = match kwargs.get_item("tis")? {
        Some(tis) => tis,
        None => args.get_item(0)?,
    };
    let mut registered = Vec::new();
    for ti in tis.try_iter()? {
        let ti = ti?;
        registered.push((
            ti.getattr("id")?,
            instance.call_method1("get_task_key", (&ti,))?,
        ));
        instance.call_method1("_register_task", (&ti,))?;
    }
    let rejected = wrapped.call(args, Some(kwargs))?;
    let rejected_ids = PySet::empty(py)?;
    for ti in rejected.try_iter()? {
        rejected_ids.add(ti?.getattr("id")?)?;
    }
    let finished = attr(py, "airflow.utils.state", "State")?.getattr("finished")?;
    let buffer = instance.getattr("event_buffer")?;
    let running = instance.getattr("running")?;
    let no_event = (py.None(), py.None()).into_pyobject(py)?;
    for (id, key) in registered {
        let event = buffer.call_method1("get", (&key, &no_event))?;
        if !rejected_ids.contains(id)? && !finished.contains(event.get_item(0)?)? {
            running.call_method1("add", (key,))?;
        }
    }
    Ok(rejected)
}

#[pyfunction]
#[pyo3(signature = (conf_source=None))]
fn get_execution_api_server_url(
    py: Python<'_>,
    conf_source: Option<&Bound<'_, PyAny>>,
) -> PyResult<String> {
    let configured;
    let source = match conf_source {
        Some(source) => source,
        None => {
            configured = config(py)?;
            &configured
        }
    };
    let kwargs = PyDict::new(py);
    kwargs.set_item("fallback", py.None())?;
    let explicit =
        source.call_method("get", ("core", "execution_api_server_url"), Some(&kwargs))?;
    if !explicit.is_none() {
        return explicit.extract();
    }
    kwargs.set_item("fallback", "/")?;
    let base = source.call_method("get", ("api", "base_url"), Some(&kwargs))?;
    let base = base.extract::<Option<String>>()?.unwrap_or_default();
    let base = if base.is_empty() || base.starts_with('/') {
        let port = source.call_method1("getint", ("api", "port"))?;
        format!("http://localhost:{port}{base}")
    } else {
        base
    };
    Ok(format!("{}/execution/", base.trim_end_matches('/')))
}

#[pyfunction]
fn jwt_generator<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    crate::compat::python::api_fastapi::auth::execution_jwt_generator(slf.py())
}

#[pyfunction]
#[pyo3(signature = (cls, **kwargs))]
fn __init_subclass__(cls: &Bound<'_, PyAny>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    super_base(cls)?.call_method("__init_subclass__", (), kwargs)?;
    let py = cls.py();
    let own = cls.getattr("__dict__")?;
    let function_wrapper = attr(py, "wrapt", "FunctionWrapper")?;
    // Providers can submit work and report results without calling the base
    // implementation. Capture identity before invoking those overrides.
    for (name, adapter) in [
        (
            "queue_workload",
            wrap_pyfunction!(register_queued_task, py)?,
        ),
        (
            "try_adopt_task_instances",
            wrap_pyfunction!(register_adopted_tasks, py)?,
        ),
    ] {
        let implementation = own.call_method1("get", (name,))?;
        if implementation.is_truthy()? {
            cls.setattr(name, function_wrapper.call1((implementation, adapter))?)?;
        }
    }

    cls.setattr("_legacy_warned", PySet::empty(py)?)?;
    let supported = cls.getattr("supported_workload_types")?;
    let mut updated = supported.clone();
    for (flag, kind) in [
        ("supports_callbacks", "EXECUTE_CALLBACK"),
        ("supports_connection_test", "TEST_CONNECTION"),
    ] {
        let value = own.call_method1("get", (flag,))?;
        if value.is_instance_of::<PyBool>() {
            let enabled = value.is_truthy()?;
            let (verb, preposition) = if enabled {
                ("Add", "to")
            } else {
                ("Remove", "from")
            };
            warn(
                py,
                &format!(
                    "{}: setting `{flag} = {value}` as a class attribute is deprecated. {verb} `WorkloadType.{kind}` {preposition} `supported_workload_types` instead.",
                    cls.getattr("__name__")?,
                ),
            )?;
            updated = update_workload_types(&updated, workload_type(py, kind)?, enabled)?;
            cls.delattr(flag)?;
        }
    }
    if !updated.is(&supported) && !own.contains("supported_workload_types")? {
        cls.setattr("supported_workload_types", updated)?;
    }
    for (legacy, replacement) in [
        ("trigger_tasks", "trigger_workloads"),
        ("trigger_connection_tests", "trigger_workloads"),
        (
            "order_queued_tasks_by_priority",
            "_get_workloads_to_schedule",
        ),
    ] {
        if own.contains(legacy)? {
            warn(
                py,
                &format!(
                    "{} overrides `{legacy}`, which BaseExecutor no longer calls: the override will not be invoked during scheduling. Override `{replacement}` instead.",
                    cls.getattr("__name__")?,
                ),
            )?;
        }
    }
    Ok(())
}

fn module_log(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("logging")?
        .call_method1("getLogger", (MODULE_PATH,))
}

fn warn(py: Python<'_>, message: &str) -> PyResult<()> {
    py.import("warnings")?.call_method1(
        "warn",
        (
            message,
            attr(py, "airflow.exceptions", "RemovedInAirflow4Warning")?,
            2,
        ),
    )?;
    module_log(py)?.call_method1("warning", (message,))?;
    Ok(())
}

#[pyfunction]
fn _warn_legacy_property(cls: &Bound<'_, PyAny>, prop_name: &str, message: &str) -> PyResult<()> {
    let warned = cls.getattr("_legacy_warned")?;
    if !warned.contains(prop_name)? {
        warned.call_method1("add", (prop_name,))?;
        warn(cls.py(), message)?;
    }
    Ok(())
}

fn update_workload_types<'py>(
    supported: &Bound<'py, PyAny>,
    kind: Bound<'py, PyAny>,
    enabled: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let operation = if enabled { "union" } else { "difference" };
    supported.call_method1(operation, (PyTuple::new(supported.py(), [kind])?,))
}

#[pyfunction]
fn _set_workload_type_supported(
    slf: &Bound<'_, PyAny>,
    workload_type: Bound<'_, PyAny>,
    supported: bool,
) -> PyResult<()> {
    let updated = update_workload_types(
        &slf.getattr("supported_workload_types")?,
        workload_type,
        supported,
    )?;
    slf.setattr("supported_workload_types", updated)
}

#[pyclass(module = "airflow.executors.base_executor", frozen)]
struct LegacyWorkloadFlag {
    name: &'static str,
    kind: &'static str,
}

impl LegacyWorkloadFlag {
    fn new(name: &'static str, kind: &'static str) -> Self {
        Self { name, kind }
    }
}

#[pymethods]
impl LegacyWorkloadFlag {
    fn __get__(
        &self,
        instance: Option<&Bound<'_, PyAny>>,
        owner: Option<&Bound<'_, PyType>>,
    ) -> PyResult<bool> {
        let target = instance
            .or_else(|| owner.map(Bound::as_any))
            .ok_or_else(|| {
                PyTypeError::new_err(format!(
                    "{} must be accessed through a BaseExecutor class or instance",
                    self.name
                ))
            })?;
        self.warn(target)?;
        target
            .getattr("supported_workload_types")?
            .contains(workload_type(target.py(), self.kind)?)
    }

    fn __set__(&self, instance: &Bound<'_, PyAny>, value: bool) -> PyResult<()> {
        self.warn(instance)?;
        instance.call_method1(
            "_set_workload_type_supported",
            (workload_type(instance.py(), self.kind)?, value),
        )?;
        Ok(())
    }
}

impl LegacyWorkloadFlag {
    fn warn(&self, target: &Bound<'_, PyAny>) -> PyResult<()> {
        target.call_method1(
            "_warn_legacy_property",
            (
                self.name,
                format!(
                    "{} is deprecated. Use WorkloadType.{} in supported_workload_types instead.",
                    self.name, self.kind,
                ),
            ),
        )?;
        Ok(())
    }
}

#[pyfunction]
#[pyo3(signature = (slf, team_name=None))]
fn conf_init(slf: &Bound<'_, PyAny>, team_name: Option<&Bound<'_, PyAny>>) -> PyResult<()> {
    slf.setattr("team_name", team_name)
}

#[pyfunction]
#[pyo3(signature = (slf, method, *args, **kwargs))]
fn team_config<'py>(
    slf: &Bound<'py, PyAny>,
    method: &str,
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let options = match kwargs {
        Some(kwargs) => kwargs.copy()?,
        None => PyDict::new(py),
    };
    if options.contains("team_name")? {
        return Err(PyTypeError::new_err(format!(
            "{method}() got multiple values for keyword argument 'team_name'"
        )));
    }
    options.set_item("team_name", slf.getattr("team_name")?)?;
    config(py)?.call_method(method, args, Some(&options))
}

#[pyfunction]
fn utc_now(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("pendulum")?.call_method1("now", ("UTC",))
}

#[pyfunction]
fn elapsed(slf: &Bound<'_, PyAny>) -> PyResult<f64> {
    utc_now(slf.py())?
        .sub(slf.getattr("first_attempt_time")?)?
        .call_method0("total_seconds")?
        .extract()
}

#[pyfunction]
fn can_try_again(slf: &Bound<'_, PyAny>) -> PyResult<bool> {
    let tries_after_min: u64 = slf.getattr("tries_after_min")?.extract()?;
    if tries_after_min > 0 {
        return Ok(false);
    }
    let tries = slf.getattr("total_tries")?.extract::<u64>()? + 1;
    slf.setattr("total_tries", tries)?;
    let elapsed: f64 = slf.getattr("elapsed")?.extract()?;
    if elapsed > slf.getattr("MIN_SECONDS")?.extract::<f64>()? {
        slf.setattr("tries_after_min", tries_after_min + 1)?;
    }
    module_log(slf.py())?.call_method1("debug", ("elapsed=%s tries=%s", elapsed, tries))?;
    Ok(true)
}

fn register_supporting_classes(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let method = attr(py, "functools", "partialmethod")?;
    let ns = namespace(py)?;
    ns.set_item(
        "__init__",
        method.call1((wrap_pyfunction!(conf_init, py)?,))?,
    )?;
    let forward = wrap_pyfunction!(team_config, py)?;
    for name in [
        "get",
        "getboolean",
        "getjson",
        "getint",
        "getsection",
        "has_option",
        "get_mandatory_value",
    ] {
        ns.set_item(name, method.call1((&forward, name))?)?;
    }
    define_class(module, "ExecutorConf", PyTuple::empty(py), ns)?;

    let ns = namespace(py)?;
    ns.set_item("MIN_SECONDS", 10)?;
    ns.set_item(
        "__init__",
        method.call1((wrap_pyfunction!(retry_init, py)?,))?,
    )?;
    ns.set_item(
        "can_try_again",
        method.call1((wrap_pyfunction!(can_try_again, py)?,))?,
    )?;
    ns.set_item(
        "elapsed",
        attr(py, "builtins", "property")?.call1((wrap_pyfunction!(elapsed, py)?,))?,
    )?;
    define_class(module, "RunningRetryAttemptType", PyTuple::empty(py), ns)
}

#[pyfunction]
fn retry_init(slf: &Bound<'_, PyAny>) -> PyResult<()> {
    slf.setattr("total_tries", 0)?;
    slf.setattr("tries_after_min", 0)?;
    slf.setattr("first_attempt_time", utc_now(slf.py())?)
}

#[pyfunction]
#[pyo3(signature = (workload, *, server=None, dry_run=false, subprocess_logs_to_stdout=None, proctitle=None))]
fn run_workload<'py>(
    workload: &Bound<'py, PyAny>,
    server: Option<&Bound<'py, PyAny>>,
    dry_run: bool,
    subprocess_logs_to_stdout: Option<bool>,
    proctitle: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = workload.py();
    let kwargs = PyDict::new(py);
    let log_to_stdout = match subprocess_logs_to_stdout {
        Some(value) => value,
        None => {
            kwargs.set_item("fallback", false)?;
            let configured = config(py)?.call_method(
                "getboolean",
                ("logging", "task_logs_to_stdout"),
                Some(&kwargs),
            )?;
            kwargs.clear();
            configured.extract()?
        }
    };
    if py.import("sys")?.getattr("platform")?.ne("darwin")? {
        let title = match proctitle {
            Some(title) if title.is_truthy()? => title.extract()?,
            _ => format!("airflow supervisor: {}", workload.getattr("display_name")?),
        };
        crate::compat::process_title::set_process_title(py, &title)?;
    }
    if let Some(server) = server {
        kwargs.set_item("server", server)?;
    } else {
        kwargs.set_item("server", get_execution_api_server_url(py, None)?)?;
    }
    let (module, supervisor) = if workload.is_instance(&attr(py, WORKLOADS, "ExecuteTask")?)? {
        copy_fields(
            &kwargs,
            workload,
            &["ti", "bundle_info", "dag_rel_path", "token", "log_path"],
        )?;
        kwargs.set_item("dry_run", dry_run)?;
        kwargs.set_item("subprocess_logs_to_stdout", log_to_stdout)?;
        match workload.getattr("sentry_integration") {
            Ok(value) => kwargs.set_item("sentry_integration", value)?,
            Err(error) if error.is_instance_of::<PyAttributeError>(py) => {
                kwargs.set_item("sentry_integration", "")?
            }
            Err(error) => return Err(error),
        }
        ("airflow.sdk.execution_time.supervisor", "supervise_task")
    } else if workload.is_instance(&attr(py, WORKLOADS, "ExecuteCallback")?)? {
        copy_fields(
            &kwargs,
            workload,
            &["dag_rel_path", "log_path", "bundle_info", "token"],
        )?;
        let callback = workload.getattr("callback")?;
        let data = callback.getattr("data")?;
        let encoding_key = attr(
            py,
            "airflow.executors.workloads.callback",
            "CALLBACK_KWARGS_ENCODING_KEY",
        )?;
        let encoding = data.call_method1("get", (encoding_key,))?;
        if encoding.is_truthy()? {
            kwargs.set_item("callback_kwargs_encoding", encoding)?;
        }
        kwargs.set_item("id", callback.getattr("id")?)?;
        kwargs.set_item("callback_path", data.call_method1("get", ("path", ""))?)?;
        kwargs.set_item(
            "callback_kwargs",
            data.call_method1("get", ("kwargs", PyDict::new(py)))?,
        )?;
        (
            "airflow.sdk.execution_time.callback_supervisor",
            "supervise_callback",
        )
    } else if workload.is_instance(&attr(py, WORKLOADS, "TestConnection")?)? {
        copy_fields(
            &kwargs,
            workload,
            &[
                "connection_test_id",
                "connection_id",
                "timeout",
                "token",
                "team_name",
            ],
        )?;
        (
            "airflow.sdk.execution_time.connection_test_supervisor",
            "supervise_connection_test",
        )
    } else {
        return Err(PyValueError::new_err(format!(
            "Unknown workload type: {}",
            workload.get_type().name()?
        )));
    };
    attr(py, module, supervisor)?.call((), Some(&kwargs))
}

fn copy_fields(
    kwargs: &Bound<'_, PyDict>,
    object: &Bound<'_, PyAny>,
    names: &[&str],
) -> PyResult<()> {
    for name in names {
        kwargs.set_item(name, object.getattr(*name)?)?;
    }
    Ok(())
}

#[pyfunction(pass_module)]
fn __getattr__<'py>(module: &Bound<'py, PyModule>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let value = match name {
        "PARALLELISM" => crate::compat::python::configuration::parallelism(py)?,
        _ => return Err(pyo3::exceptions::PyAttributeError::new_err(name.to_owned())),
    };
    module.setattr(name, &value)?;
    Ok(value)
}
