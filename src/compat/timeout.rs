use pyo3::prelude::*;
type Obj<'py> = Bound<'py, PyAny>;
#[pyfunction]
fn expired(py: Python<'_>, message: &str, _signal: i32, _frame: &Obj<'_>) -> PyResult<()> {
    Err(PyErr::from_value(
        py.import("airflow.sdk.exceptions")?
            .getattr("AirflowTaskTimeout")?
            .call1((message,))?,
    ))
}

pub(super) fn timer<'py>(seconds: Obj<'py>, message: String, required: bool) -> PyResult<Obj<'py>> {
    let py = seconds.py();
    let stack = py.import("contextlib")?.call_method0("ExitStack")?;
    if seconds.le(0)? {
        return Ok(stack);
    }
    let signal = py.import("signal")?;
    let threads = py.import("threading")?;
    if !signal.hasattr("SIGALRM")?
        || !threads
            .call_method0("current_thread")?
            .is(&threads.call_method0("main_thread")?)
    {
        if required {
            return Err(pyo3::exceptions::PyRuntimeError::new_err(
                "Task timeout requires SIGALRM on the main thread",
            ));
        }
        return Ok(stack);
    }
    let alarm = signal.getattr("SIGALRM")?;
    let timer = signal.getattr("ITIMER_REAL")?;

    let handler = py
        .import("functools")?
        .call_method1("partial", (wrap_pyfunction!(expired, py)?, message))?;
    let (delay, interval) = signal
        .call_method1("getitimer", (&timer,))?
        .extract::<(f64, f64)>()?;
    let previous = signal.call_method1("signal", (&alarm, handler))?;
    if delay > 0.0 {
        stack.call_method1(
            "callback",
            (signal.getattr("setitimer")?, &timer, delay, interval),
        )?;
    }
    stack.call_method1("callback", (signal.getattr("signal")?, alarm, previous))?;
    stack.call_method1("callback", (signal.getattr("setitimer")?, &timer, 0))?;
    if let Err(err) = signal.call_method1("setitimer", (&timer, seconds)) {
        stack.call_method0("close")?;
        return Err(err);
    }
    Ok(stack)
}
