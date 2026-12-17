use pyo3::{
    exceptions::{PyException, PyValueError},
    prelude::*,
    types::{PyDict, PyFloat, PyInt, PySet},
};
type Obj<'p> = Bound<'p, PyAny>;
pub const MODULE_PATH: &str = "airflow.sdk.bases.sensor";

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
    m.add_function(wrap_pyfunction!(poke_mode_only, &m)?)?;
    Ok(m)
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let builtins = py.import("builtins")?;
    let method = py.import("functools")?.getattr("partialmethod")?;
    let result = PyDict::new(py);
    result.set_item("__module__", MODULE_PATH)?;
    result.set_item(
        "__init__",
        method.call1((wrap_pyfunction!(result_init, m)?,))?,
    )?;
    result.set_item("__bool__", method.call1((wrap_pyfunction!(done, m)?,))?)?;
    m.add(
        "PokeReturnValue",
        builtins.call_method1(
            "type",
            ("PokeReturnValue", (builtins.getattr("object")?,), result),
        )?,
    )?;
    let base = py
        .import(crate::compat::python::sdk::bases::operator::MODULE_PATH)?
        .getattr("BaseOperator")?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item("_is_sensor", true)?;
    ns.set_item("ui_color", "#e6f1f2")?;
    ns.set_item("valid_modes", vec!["poke", "reschedule"])?;
    // A preloaded Provider can leave stock BaseOperatorMeta in charge. Its
    // defaults decorator expects a Python function with a globals dictionary.
    ns.set_item("__init__", method.call1((wrap_pyfunction!(init, m)?,))?)?;
    ns.set_item("execute", wrap_pyfunction!(execute, m)?)?;
    ns.set_item("poke", method.call1((wrap_pyfunction!(poke, m)?,))?)?;
    ns.set_item(
        "resume_execution",
        method.call1((wrap_pyfunction!(resume_execution, m)?,))?,
    )?;
    ns.set_item(
        "reschedule",
        builtins.call_method1("property", (wrap_pyfunction!(reschedule, m)?,))?,
    )?;
    ns.set_item(
        "get_serialized_fields",
        builtins.call_method1(
            "classmethod",
            (wrap_pyfunction!(get_serialized_fields, m)?,),
        )?,
    )?;
    m.add(
        "BaseSensorOperator",
        base.get_type().call1(("BaseSensorOperator", (base,), ns))?,
    )
}

#[pyfunction(signature=(obj,is_done,xcom_value=None))]
fn result_init(obj: Obj<'_>, is_done: Obj<'_>, xcom_value: Option<Obj<'_>>) -> PyResult<()> {
    obj.setattr("is_done", is_done)?;
    obj.setattr("xcom_value", xcom_value)
}
#[pyfunction]
fn done(obj: Obj<'_>) -> PyResult<Obj<'_>> {
    obj.getattr("is_done")
}

fn parent<'p>(obj: &Obj<'p>) -> PyResult<Obj<'p>> {
    let py = obj.py();
    py.import("builtins")?.call_method1(
        "super",
        (py.import(MODULE_PATH)?.getattr("BaseSensorOperator")?, obj),
    )
}

#[pyfunction]
fn get_serialized_fields(cls: Obj<'_>) -> PyResult<Obj<'_>> {
    parent(&cls)?
        .call_method0("get_serialized_fields")?
        .call_method1(
            "union",
            (PySet::new(cls.py(), ["reschedule", "_is_sensor"])?,),
        )
}

#[pyfunction]
fn reschedule(task: Obj<'_>) -> PyResult<bool> {
    task.getattr("mode")?.eq("reschedule")
}

#[pyfunction]
fn mode_getter(_obj: Obj<'_>) -> &'static str {
    "poke"
}
#[pyfunction]
fn mode_setter(_obj: Obj<'_>, value: Obj<'_>) -> PyResult<()> {
    if !value.eq("poke")? {
        return Err(PyValueError::new_err(format!(
            "Cannot set mode to '{value}'. Only 'poke' is acceptable"
        )));
    }
    Ok(())
}
#[pyfunction]
fn poke_mode_only(cls: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = cls.py();
    let b = py.import("builtins")?;
    if !b
        .call_method1(
            "issubclass",
            (&cls, py.import(MODULE_PATH)?.getattr("BaseSensorOperator")?),
        )?
        .is_truthy()?
    {
        return Err(PyValueError::new_err(format!(
            "poke_mode_only decorator should only be applied to subclasses of BaseSensorOperator, got:{cls}."
        )));
    }
    cls.setattr(
        "mode",
        b.call_method1(
            "property",
            (
                wrap_pyfunction!(mode_getter, py)?,
                wrap_pyfunction!(mode_setter, py)?,
            ),
        )?,
    )?;
    Ok(cls)
}

fn delta(py: Python<'_>, seconds: f64) -> PyResult<Obj<'_>> {
    py.import("datetime")?
        .call_method1("timedelta", (0, seconds))
}

fn duration<'p>(value: Obj<'p>, name: &str) -> PyResult<Obj<'p>> {
    let py = value.py();
    if value.is_instance(&py.import("datetime")?.getattr("timedelta")?)? {
        return Ok(value);
    }
    if (value.is_instance_of::<PyInt>() || value.is_instance_of::<PyFloat>()) && value.ge(0)? {
        return delta(py, value.extract()?);
    }
    Err(PyValueError::new_err(format!(
        "Operator arg `{name}` must be timedelta object or a non-negative number"
    )))
}

#[pyfunction(name="__init__",signature=(task,**kwargs),text_signature="(self, *, poke_interval=60, timeout=None, soft_fail=False, mode='poke', exponential_backoff=False, max_wait=None, silent_fail=False, never_fail=False, **kwargs)")]
fn init(task: Obj<'_>, kwargs: Option<Bound<'_, PyDict>>) -> PyResult<()> {
    let py = task.py();
    let kw = kwargs.unwrap_or_else(|| PyDict::new(py));
    let interval = kw.call_method1("pop", ("poke_interval", 60))?;
    let mut timeout = kw.call_method1("pop", ("timeout", py.None()))?;
    let mode = kw.call_method1("pop", ("mode", "poke"))?;
    let max_wait = kw.call_method1("pop", ("max_wait", py.None()))?;
    let flags = PyDict::new(py);
    for name in [
        "soft_fail",
        "never_fail",
        "silent_fail",
        "exponential_backoff",
    ] {
        flags.set_item(name, kw.call_method1("pop", (name, false))?)?;
    }
    parent(&task)?.call_method("__init__", (), Some(&kw))?;
    if timeout.is_none() {
        timeout = py
            .import("airflow.sdk.configuration")?
            .getattr("conf")?
            .call_method1("getfloat", ("sensors", "default_timeout"))?;
    }
    for (name, value) in [("poke_interval", interval), ("timeout", timeout)] {
        let seconds = duration(value, name)?.call_method0("total_seconds")?;
        if seconds.lt(0)? {
            return Err(PyValueError::new_err(format!(
                "The {name} must be a non-negative number"
            )));
        }
        task.setattr(name, seconds)?;
    }
    task.setattr("mode", &mode)?;
    task.setattr(
        "max_wait",
        if max_wait.is_none() {
            max_wait
        } else {
            duration(max_wait, "max_wait")?
        },
    )?;
    for (name, value) in flags.iter() {
        task.setattr(name.cast::<pyo3::types::PyString>()?, value)?;
    }
    if task.getattr("soft_fail")?.is_truthy()? && task.getattr("never_fail")?.is_truthy()? {
        return Err(PyValueError::new_err(
            "soft_fail and never_fail are mutually exclusive, you can not provide both.",
        ));
    }
    let modes = task.getattr("valid_modes")?;
    if !modes.contains(&mode)? {
        let dag = if task.call_method0("has_dag")?.is_truthy()? {
            task.getattr("dag_id")?.to_string()
        } else {
            String::new()
        };
        return Err(PyValueError::new_err(format!(
            "The mode must be one of {modes},'{dag} .{}'; received '{mode}'.",
            task.getattr("task_id")?
        )));
    }
    Ok(())
}

fn exception<'p>(py: Python<'p>, name: &str) -> PyResult<Obj<'p>> {
    py.import("airflow.sdk.exceptions")?.getattr(name)
}
#[pyfunction(signature=(task,context))]
fn poke(task: Obj<'_>, context: Obj<'_>) -> PyResult<()> {
    let _ = context;
    Err(PyErr::from_value(
        exception(task.py(), "AirflowException")?.call1(("Override me.",))?,
    ))
}

fn failure(task: &Obj<'_>, err: PyErr, soft: bool) -> PyResult<PyErr> {
    let py = task.py();
    for flag in ["soft_fail", "never_fail"] {
        if (soft || flag == "never_fail") && task.getattr(flag)?.is_truthy()? {
            let skip = PyErr::from_value(
                exception(py, "AirflowSkipException")?
                    .call1((format!("Skipping due to {flag} is set to True."),))?,
            );
            skip.set_cause(py, Some(err));
            return Ok(skip);
        }
    }
    Ok(err)
}

#[pyfunction]
fn resume_execution<'p>(
    task: Obj<'p>,
    next_method: Obj<'p>,
    next_kwargs: Obj<'p>,
    context: Obj<'p>,
) -> PyResult<Obj<'p>> {
    let py = task.py();
    let mut err = match parent(&task)?
        .call_method1("resume_execution", (next_method, next_kwargs, context))
    {
        Ok(value) => return Ok(value),
        Err(err) => err,
    };
    if err.matches(py, exception(py, "TaskDeferralTimeout")?)? {
        let timeout = PyErr::from_value(
            exception(py, "AirflowSensorTimeout")?.call(
                err.value(py)
                    .getattr("args")?
                    .cast::<pyo3::types::PyTuple>()?,
                None,
            )?,
        );
        timeout.set_cause(py, Some(err));
        err = timeout;
    }
    if err.matches(py, exception(py, "AirflowException")?)?
        || err.matches(py, exception(py, "TaskDeferralError")?)?
    {
        return Err(failure(&task, err, true)?);
    }
    Err(err)
}

fn poll<'p>(task: &Obj<'p>, context: &Obj<'p>) -> PyResult<Obj<'p>> {
    let py = task.py();
    let err = match task.call_method1("poke", (context,)) {
        Ok(result) => return Ok(result),
        Err(err) => err,
    };
    for name in [
        "AirflowSensorTimeout",
        "AirflowTaskTimeout",
        "AirflowFailException",
    ] {
        if err.matches(py, exception(py, name)?)? {
            return Err(failure(task, err, true)?);
        }
    }
    if err.matches(py, exception(py, "AirflowSkipException")?)?
        || !err.is_instance_of::<PyException>(py)
    {
        return Err(err);
    }
    if task.getattr("silent_fail")?.is_truthy()? {
        let trace = py
            .import("traceback")?
            .call_method1("format_exception", (err.value(py),))?;
        task.getattr("log")?.call_method1(
            "error",
            (
                "Sensor poke failed: \n %s",
                pyo3::types::PyString::new(py, "").call_method1("join", (trace,))?,
            ),
        )?;
        return Ok(py.None().into_bound(py));
    }
    Err(failure(task, err, false)?)
}

// Rescheduled attempts share a wall-clock origin supplied by the task runtime.
struct Clock<'p> {
    now: Obj<'p>,
    start: Obj<'p>,
    wall: bool,
}
impl<'p> Clock<'p> {
    fn new(task: &Obj<'p>, context: &Obj<'p>) -> PyResult<Self> {
        let py = task.py();
        let wall = task.getattr("reschedule")?.is_truthy()?;
        let (now, start) = if wall {
            let now = py
                .import("airflow.sdk")?
                .getattr("timezone")?
                .getattr("utcnow")?;
            let first = context
                .get_item("ti")?
                .call_method1("get_first_reschedule_date", (context,))?;
            let start = if first.is_truthy()? {
                first
            } else {
                now.call0()?
            };
            (now, start)
        } else {
            let now = py.import("time")?.getattr("monotonic")?;
            let start = now.call0()?;
            (now, start)
        };
        Ok(Self { now, start, wall })
    }
    fn elapsed(&self) -> PyResult<f64> {
        let diff = self.now.call0()?.sub(&self.start)?;
        if self.wall {
            diff.call_method0("total_seconds")?.extract()
        } else {
            diff.extract()
        }
    }
}

fn interval(task: &Obj<'_>, clock: &Clock<'_>, count: i32, timeout: f64) -> PyResult<f64> {
    let py = task.py();
    let base: f64 = task.getattr("poke_interval")?.extract()?;
    if !task.getattr("exponential_backoff")?.is_truthy()? {
        return Ok(base);
    }
    let prefix = format!(
        "{}#{}#{}",
        task.getattr("dag_id")?,
        task.getattr("task_id")?,
        clock.start
    );
    let hash = py.import("hashlib")?.getattr("sha1")?;
    let kw = PyDict::new(py);
    kw.set_item("usedforsecurity", false)?;
    let jitter = |n: i32| -> PyResult<f64> {
        let min = (base * 2f64.powi(n - 2)) as u64;
        let min = min.max(1);
        let cap = 86_399_999_999_999_u64;
        if min >= cap {
            return Ok(cap as f64);
        }
        let digest = hash
            .call((format!("{prefix}#{n}").as_bytes(),), Some(&kw))?
            .call_method0("digest")?
            .extract::<Vec<u8>>()?;
        let offset = digest
            .into_iter()
            .fold(0u64, |v, b| (v * 256 + u64::from(b)) % min);
        Ok((min + offset).min(cap) as f64)
    };
    // A rescheduled task has no local counter. Replay the deterministic delays.
    let mut delay = if clock.wall {
        let elapsed = clock.elapsed()?;
        let mut cumulative = 0.;
        let mut attempt = 1;
        loop {
            let interval = jitter(attempt)?;
            cumulative += interval;
            if cumulative > elapsed {
                break interval;
            }
            attempt += 1;
        }
    } else {
        jitter(count)?
    };
    delay = delay.min(timeout - clock.elapsed()?.trunc());
    let limit = task.getattr("max_wait")?;
    if limit.is_truthy()? {
        delay = delay.min(limit.call_method0("total_seconds")?.extract()?);
    }
    task.getattr("log")?.call_method1(
        "info",
        ("new %s interval is %s", task.getattr("mode")?, delay),
    )?;
    Ok(delay)
}

#[pyfunction]
fn execute<'p>(task: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = task.py();
    let clock = Clock::new(&task, &context)?;
    let mut count = 1;
    loop {
        let result = poll(&task, &context)?;
        if result.is_truthy()? {
            let value =
                if result.is_instance(&py.import(MODULE_PATH)?.getattr("PokeReturnValue")?)? {
                    result.getattr("xcom_value")?
                } else {
                    py.None().into_bound(py)
                };
            task.getattr("log")?
                .call_method1("info", ("Success criteria met. Exiting.",))?;
            return Ok(value);
        }
        let timeout: f64 = task.getattr("timeout")?.extract()?;
        let elapsed = clock.elapsed()?;
        if elapsed > timeout {
            let kind = if task.getattr("soft_fail")?.is_truthy()? {
                "AirflowSkipException"
            } else {
                "AirflowSensorTimeout"
            };
            return Err(PyErr::from_value(exception(py,kind)?.call1((format!("Sensor has timed out; run duration of {elapsed:?} seconds exceeds the specified timeout of {timeout:?}."),))?));
        }
        let delay = interval(&task, &clock, count, timeout)?;
        if clock.wall {
            let date = clock.now.call0()?.add(delta(py, delay)?)?;
            return Err(PyErr::from_value(
                exception(py, "AirflowRescheduleException")?.call1((date,))?,
            ));
        }
        py.import("time")?.call_method1("sleep", (delay,))?;
        count += 1;
    }
}
