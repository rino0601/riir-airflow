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

pub(super) fn exports(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add("TRIGGER_FAIL_REPR", "__fail__")?;
    let options = PyDict::new(py);
    options.set_item("module", MODULE_PATH)?;
    options.set_item("type", py.import("builtins")?.getattr("str")?)?;
    m.add(
        "TriggerFailureReason",
        py.import("enum")?.getattr("Enum")?.call(
            (
                "TriggerFailureReason",
                vec![
                    ("TRIGGER_TIMEOUT", "Trigger timeout"),
                    ("TRIGGER_FAILURE", "Trigger failure"),
                ],
            ),
            Some(&options),
        )?,
    )?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item(
        "tracker",
        py.import("contextvars")?
            .call_method1("ContextVar", ("ExecutorSafeguard_sentinel",))?,
    )?;
    ns.set_item(
        "test_mode",
        py.import("sys")?
            .getattr("modules")?
            .contains("airflow.configuration")?
            && py
                .import("airflow.sdk.configuration")?
                .getattr("conf")?
                .call_method1("getboolean", ("core", "unit_test_mode"))?
                .is_truthy()?,
    )?;
    let b = py.import("builtins")?;
    ns.set_item("sentinel_value", b.call_method0("object")?)?;
    ns.set_item(
        "decorator",
        b.call_method1("classmethod", (wrap_pyfunction!(decorate, m)?,))?,
    )?;
    m.add(
        "ExecutorSafeguard",
        b.call_method1("type", ("ExecutorSafeguard", PyTuple::empty(py), ns))?,
    )?;
    m.add_function(wrap_pyfunction!(event_loop, m)?)?;
    Ok(())
}

#[pyfunction]
fn event_loop(py: Python<'_>) -> PyResult<Loop> {
    let asyncio = py.import("asyncio")?;
    if asyncio.call_method0("get_running_loop").is_ok() {
        return Err(PyRuntimeError::new_err(
            "event_loop() cannot be used from a running event loop",
        ));
    }
    Ok(Loop(asyncio.call_method0("Runner")?.unbind()))
}
#[pyclass]
struct Loop(Py<PyAny>);
#[pymethods]
impl Loop {
    fn __enter__<'p>(&self, py: Python<'p>) -> PyResult<Obj<'p>> {
        self.0.bind(py).call_method0("get_loop")
    }
    fn __exit__(
        &self,
        py: Python<'_>,
        _kind: Obj<'_>,
        _value: Obj<'_>,
        _trace: Obj<'_>,
    ) -> PyResult<()> {
        self.0.bind(py).call_method0("close")?;
        Ok(())
    }
}

#[pyfunction]
fn decorate(cls: Obj<'_>, func: Obj<'_>) -> PyResult<defaults::Constructor> {
    let py = cls.py();
    let f = py.import("functools")?;
    let wrapper = f.call_method1("partial", (wrap_pyfunction!(guarded, py)?, cls, &func))?;
    f.call_method1("update_wrapper", (&wrapper, func))?;
    Ok(defaults::Constructor(wrapper.unbind()))
}
#[pyfunction(signature=(cls,func,task,/,*args,**kwargs))]
fn guarded(
    cls: Obj<'_>,
    func: Obj<'_>,
    task: Obj<'_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<Dict<'_>>,
) -> PyResult<Py<PyAny>> {
    let py = task.py();
    let kw = kwargs.unwrap_or_else(|| PyDict::new(py));
    let name = task.get_type().name()?;
    let sentinel = kw.call_method1("pop", (format!("{name}__sentinel"), py.None()))?;
    let tracker = cls.getattr("tracker")?;
    let authorized = sentinel.is(&cls.getattr("sentinel_value")?);
    let outside = !cls.getattr("test_mode")?.is_truthy()?
        && !tracker.call_method1("get", (py.None(),))?.is(&task);
    if !authorized && outside {
        let msg = format!("{name}.execute cannot be called outside of the Task Runner!");
        if !task.getattr("allow_nested_operators")?.is_truthy()? {
            return Err(PyRuntimeError::new_err(msg));
        }
        task.getattr("log")?.call_method1("warning", (msg,))?;
    }
    let token = if authorized || outside {
        Some(tracker.call_method1("set", (&task,))?)
    } else {
        None
    };
    let result = func.call(
        PyTuple::new(
            py,
            std::iter::once(task).chain(args.iter()).collect::<Vec<_>>(),
        )?,
        Some(&kw),
    );
    if let Some(t) = token {
        tracker.call_method1("reset", (t,))?;
    }
    result.map(Bound::unbind)
}
