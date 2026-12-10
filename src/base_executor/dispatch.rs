use pyo3::exceptions::PyNotImplementedError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

use super::{WORKLOADS, attr, workload_type};

#[pyfunction]
pub(super) fn queue_workload(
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
pub(super) fn _get_workloads_to_schedule<'py>(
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
pub(super) fn slots_occupied(slf: &Bound<'_, PyAny>) -> PyResult<isize> {
    Ok(slf.getattr("running")?.len()? as isize + queued_count(slf)?)
}

#[pyfunction]
pub(super) fn slots_available(slf: &Bound<'_, PyAny>) -> PyResult<isize> {
    execution_slots(slf, slf.getattr("slots_occupied")?.extract()?)
}

#[pyfunction]
pub(super) fn heartbeat(slf: &Bound<'_, PyAny>) -> PyResult<()> {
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
pub(super) fn _process_workloads(
    slf: &Bound<'_, PyAny>,
    workload_items: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let _ = workload_items;
    Err(PyNotImplementedError::new_err(format!(
        "{} must implement _process_workloads()",
        slf.get_type().name()?
    )))
}

#[pyfunction]
pub(super) fn trigger_workloads(slf: &Bound<'_, PyAny>, open_slots: isize) -> PyResult<()> {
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
pub(super) fn trigger_tasks(slf: &Bound<'_, PyAny>, open_slots: isize) -> PyResult<()> {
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
pub(super) fn order_queued_tasks_by_priority<'py>(
    slf: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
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
pub(super) fn fail_connection_test(slf: &Bound<'_, PyAny>, key: &Bound<'_, PyAny>) -> PyResult<()> {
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
pub(super) fn queued_tasks<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    slf.getattr("executor_queues")?
        .get_item(legacy_queue(slf, "queued_tasks", "EXECUTE_TASK")?)
}

#[pyfunction]
pub(super) fn set_queued_tasks(slf: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    slf.getattr("executor_queues")?
        .set_item(legacy_queue(slf, "queued_tasks", "EXECUTE_TASK")?, value)
}

#[pyfunction]
pub(super) fn queued_callbacks<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    slf.getattr("executor_queues")?.get_item(legacy_queue(
        slf,
        "queued_callbacks",
        "EXECUTE_CALLBACK",
    )?)
}

#[pyfunction]
pub(super) fn set_queued_callbacks(
    slf: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    slf.getattr("executor_queues")?.set_item(
        legacy_queue(slf, "queued_callbacks", "EXECUTE_CALLBACK")?,
        value,
    )
}

#[pyfunction]
pub(super) fn _get_metric_name<'py>(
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
pub(super) fn _emit_metrics(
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
pub(super) fn debug_dump(slf: &Bound<'_, PyAny>) -> PyResult<()> {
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
