use pyo3::exceptions::PyKeyError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PySet, PyTuple};

use super::{WORKLOADS, attr, workload_type};

const KEY_TYPES: &str = "airflow.executors.workloads.types";

fn uuid_type(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    attr(py, KEY_TYPES, "TaskInstanceUuid")
}

fn coordinate_type(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    attr(py, "airflow.models.taskinstancekey", "TaskInstanceKey")
}

#[pyfunction]
pub(super) fn _register_task(slf: &Bound<'_, PyAny>, ti: &Bound<'_, PyAny>) -> PyResult<()> {
    let task_id = uuid_type(slf.py())?.call1((ti.getattr("id")?,))?;
    slf.getattr("_task_coordinates")?
        .set_item(task_id, ti.getattr("key")?)
}

#[pyfunction]
pub(super) fn get_task_key<'py>(
    cls: &Bound<'py, PyAny>,
    ti: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if cls.getattr("supports_task_instance_uuid")?.is_truthy()? {
        return uuid_type(cls.py())?.call1((ti.getattr("id")?,));
    }
    ti.getattr("key")
}

#[pyfunction]
pub(super) fn get_workload_key<'py>(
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
pub(super) fn has_task(slf: &Bound<'_, PyAny>, task_instance: &Bound<'_, PyAny>) -> PyResult<bool> {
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
pub(super) fn change_state(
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
        pub(super) fn $name(slf: &Bound<'_, PyAny>, key: &Bound<'_, PyAny>, info: Option<&Bound<'_, PyAny>>) -> PyResult<()> {
            report_state(slf, key, info, $state)
        }
    )+};
}
state_methods!(fail => "FAILED", success => "SUCCESS", queued => "QUEUED", running_state => "RUNNING");

#[pyfunction]
#[pyo3(signature = (slf, dag_ids=None))]
pub(super) fn get_event_buffer<'py>(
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
pub(super) fn _drain_events_with_task_ids<'py>(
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
pub(super) fn log_task_event(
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
pub(super) fn register_queued_task<'py>(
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
pub(super) fn register_adopted_tasks<'py>(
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
