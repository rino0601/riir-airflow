use super::*;

#[pyfunction(signature=(task,context,jinja_env=None))]
pub(super) fn render_template_fields<'p>(
    task: Obj<'p>,
    context: Obj<'p>,
    jinja_env: Option<Obj<'p>>,
) -> PyResult<()> {
    let env = match jinja_env {
        Some(env) if env.is_truthy()? => env,
        _ => task.call_method0("get_template_env")?,
    };
    let seen = task.py().import("builtins")?.getattr("set")?.call0()?;
    task.call_method1(
        "_do_render_template_fields",
        (&task, task.getattr("template_fields")?, context, env, seen),
    )?;
    Ok(())
}

#[pyfunction(signature=(task,*,trigger,method_name,kwargs=None,timeout=None))]
pub(super) fn defer(
    task: Obj<'_>,
    trigger: Obj<'_>,
    method_name: Obj<'_>,
    kwargs: Option<Obj<'_>>,
    timeout: Option<Obj<'_>>,
) -> PyResult<()> {
    let py = task.py();
    let args = PyDict::new(py);
    args.set_item("trigger", trigger)?;
    args.set_item("method_name", method_name)?;
    args.set_item("kwargs", kwargs)?;
    args.set_item("timeout", timeout)?;
    Err(PyErr::from_value(
        py.import("airflow.sdk.exceptions")?
            .getattr("TaskDeferred")?
            .call((), Some(&args))?,
    ))
}

#[pyfunction(signature=(task,next_method,next_kwargs,context))]
pub(super) fn resume_execution<'p>(
    task: Obj<'p>,
    next_method: &str,
    next_kwargs: Option<Dict<'p>>,
    context: Obj<'p>,
) -> PyResult<Obj<'p>> {
    let py = task.py();
    let kw = next_kwargs.unwrap_or_else(|| PyDict::new(py));
    let module = py.import(MODULE_PATH)?;
    if !module.getattr("TRIGGER_FAIL_REPR")?.eq(next_method)? {
        return task.call_method(next_method, (context,), Some(&kw));
    }
    if let Some(trace) = kw.get_item("traceback")?
        && !trace.is_none()
    {
        let lines = pyo3::types::PyString::new(py, "\n").call_method1("join", (trace,))?;
        task.getattr("log")?
            .call_method1("error", ("Trigger failed:\n%s", lines))?;
    }
    let reason = kw.call_method1("get", ("error", "Unknown"))?;
    let kind = if reason.eq(module
        .getattr("TriggerFailureReason")?
        .getattr("TRIGGER_TIMEOUT")?)?
    {
        "TaskDeferralTimeout"
    } else {
        "TaskDeferralError"
    };
    Err(PyErr::from_value(
        py.import("airflow.sdk.exceptions")?
            .getattr(kind)?
            .call1((reason,))?,
    ))
}
#[pyfunction]
pub(super) fn execute<'p>(task: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    let asyncio = task.py().import("asyncio")?;
    if asyncio.call_method0("get_running_loop").is_ok() {
        return Err(PyRuntimeError::new_err(
            "event_loop() cannot be used from a running event loop",
        ));
    }
    let mut future = task.call_method1("aexecute", (context,))?;
    let timeout = task.getattr("execution_timeout")?;
    if timeout.is_truthy()? {
        future =
            asyncio.call_method1("wait_for", (future, timeout.call_method0("total_seconds")?))?;
    }
    asyncio.call_method1("run", (future,))
}

#[pyfunction]
pub(super) fn prepare_for_execution(task: Obj<'_>) -> PyResult<Obj<'_>> {
    let copy = task.py().import("copy")?.call_method1("copy", (task,))?;
    copy.setattr("_lock_for_execution", true)?;
    Ok(copy)
}
