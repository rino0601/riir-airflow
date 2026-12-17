use pyo3::{exceptions::PyNotImplementedError, prelude::*, types::PyDict};

pub const MODULE_PATH: &str = "airflow.sdk.bases.resumablejobmixin";
type Obj<'p> = Bound<'p, PyAny>;

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let abc = py.import("abc")?;
    let functools = py.import("functools")?;
    let method = functools.getattr("partialmethod")?;
    module.add(
        "tracer",
        py.import("opentelemetry.trace")?
            .call_method1("get_tracer", (MODULE_PATH,))?,
    )?;
    module.add(
        "stats",
        py.import("airflow.sdk._shared.observability.metrics")?
            .getattr("stats")?,
    )?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item("external_id_key", "remote_job_id")?;
    ns.set_item(
        "__init__",
        crate::compat::python::sdk::bases::operator::native_constructor(
            wrap_pyfunction!(__init__, module)?.into_any(),
        )?,
    )?;
    ns.set_item(
        "execute_resumable",
        method.call1((wrap_pyfunction!(execute_resumable, module)?,))?,
    )?;
    for hook in [
        wrap_pyfunction!(submit_job, module)?,
        wrap_pyfunction!(get_job_status, module)?,
        wrap_pyfunction!(is_job_active, module)?,
        wrap_pyfunction!(is_job_succeeded, module)?,
        wrap_pyfunction!(poll_until_complete, module)?,
        wrap_pyfunction!(get_job_result, module)?,
    ] {
        // partial carries the writable abstract flag for the native callable.
        let func = functools.call_method1("partial", (&hook,))?;
        let abstract_hook = abc.call_method1("abstractmethod", (func,))?;
        ns.set_item(hook.getattr("__name__")?, method.call1((abstract_hook,))?)?;
    }
    module.add(
        "ResumableJobMixin",
        abc.getattr("ABCMeta")?
            .call1(("ResumableJobMixin", (abc.getattr("ABC")?,), ns))?,
    )
}

#[pyfunction(signature=(task, *, durable=true, **kwargs), text_signature="(self, *, durable=True, **kwargs)")]
fn __init__(task: Obj<'_>, durable: bool, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let py = task.py();
    let mixin = py.import(MODULE_PATH)?.getattr("ResumableJobMixin")?;
    py.import("builtins")?
        .call_method1("super", (mixin, &task))?
        .call_method("__init__", (), kwargs)?;
    task.setattr("durable", durable)
}

macro_rules! abstract_hook {
    ($name:ident, $($arg:ident),+) => {
        #[pyfunction]
        fn $name(_task:Obj<'_>,$($arg:Obj<'_>),+) -> PyResult<()> {
            let _ = ($($arg,)+);
            Err(PyNotImplementedError::new_err(()))
        }
    };
}
abstract_hook!(submit_job, context);
abstract_hook!(get_job_status, external_id, context);
abstract_hook!(is_job_active, status);
abstract_hook!(is_job_succeeded, status);
abstract_hook!(poll_until_complete, external_id, context);
abstract_hook!(get_job_result, external_id, context);

enum Decision<'p> {
    Submit(Option<Obj<'p>>),
    Reconnect(Obj<'p>),
    Completed(Obj<'p>),
}

#[pyfunction]
fn execute_resumable<'p>(task: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    let decision = if task.getattr("durable")?.is_truthy()? {
        resume_decision(&task, &context)?
    } else {
        Decision::Submit(None)
    };
    match decision {
        Decision::Reconnect(id) => task.call_method1("poll_until_complete", (id, context)),
        Decision::Completed(id) => task.call_method1("get_job_result", (id, context)),
        Decision::Submit(store) => {
            let id = task.call_method1("submit_job", (&context,))?;
            if let Some(store) = store.filter(|_| !id.is_none()) {
                let key = task.getattr("external_id_key")?;
                store.call_method1("set", (&key, &id))?;
                let fields = PyDict::new(task.py());
                fields.set_item("external_id_key", key)?;
                fields.set_item("external_id", &id)?;
                task.getattr("log")?.call_method(
                    "debug",
                    ("Persisted external ID to task store",),
                    Some(&fields),
                )?;
            }
            task.call_method1("poll_until_complete", (&id, &context))?;
            task.call_method1("get_job_result", (id, context))
        }
    }
}

fn resume_decision<'p>(task: &Obj<'p>, context: &Obj<'p>) -> PyResult<Decision<'p>> {
    let py = task.py();
    let module = py.import(MODULE_PATH)?;
    let ti = context.call_method1("get", ("ti",))?;
    let tags = PyDict::new(py);
    if !ti.is_none() {
        tags.call_method1("update", (ti.getattr("stats_tags")?,))?;
    }
    let operator = task.get_type().name()?;
    tags.set_item("operator", &operator)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("tags", tags)?;
    let count = |event: &str| {
        module.getattr("stats")?.call_method(
            "incr",
            (format!("resumable_job.{event}"),),
            Some(&kwargs),
        )
    };
    let manager = module
        .getattr("tracer")?
        .call_method1("start_as_current_span", ("resumable_job.resume_decision",))?;
    let span = manager.call_method0("__enter__")?;
    let result: PyResult<_> = (|| {
        span.call_method1("set_attribute", ("operator", operator))?;
        let key = task.getattr("external_id_key")?;
        span.call_method1("set_attribute", ("resumable.external_id_key", &key))?;
        let store = context.call_method1("get", ("task_state_store",))?;
        if store.is_none() {
            span.call_method1(
                "set_attribute",
                ("resumable.decision", "no_task_state_store"),
            )?;
            task.getattr("log")?.call_method1("warning",("task_state_store not available in context, crash recovery is disabled for this run",))?;
            return Ok(Decision::Submit(None));
        }
        let id = store.call_method1("get", (&key,))?;
        let fields = PyDict::new(py);
        fields.set_item("external_id_key", key)?;
        let (decision, event, metric, level, message) = if !id.is_truthy()? {
            (
                Decision::Submit(Some(store)),
                "fresh_submit",
                "fresh_submit",
                "debug",
                "No stored external ID found; submitting fresh job",
            )
        } else {
            count("reconnect_attempt")?;
            let status = task.call_method1("get_job_status", (&id, context))?;
            span.call_method1("set_attribute", ("resumable.external_id", id.str()?))?;
            span.call_method1("set_attribute", ("resumable.prior_status", &status))?;
            fields.set_item("external_id", &id)?;
            if task
                .call_method1("is_job_active", (&status,))?
                .is_truthy()?
            {
                fields.set_item("status", status)?;
                (
                    Decision::Reconnect(id),
                    "reconnect",
                    "reconnect_success",
                    "info",
                    "Reconnecting to existing job",
                )
            } else if task
                .call_method1("is_job_succeeded", (&status,))?
                .is_truthy()?
            {
                (
                    Decision::Completed(id),
                    "already_succeeded",
                    "already_succeeded",
                    "info",
                    "Job already completed successfully, skipping resubmission",
                )
            } else {
                fields.set_item("status", status)?;
                (
                    Decision::Submit(Some(store)),
                    "terminal_resubmit",
                    "terminal_resubmit",
                    "warning",
                    "Prior job in terminal state, resubmitting fresh",
                )
            }
        };
        span.call_method1("set_attribute", ("resumable.decision", event))?;
        count(metric)?;
        task.getattr("log")?
            .call_method(level, (message,), Some(&fields))?;
        Ok(decision)
    })();
    match &result {
        Ok(_) => manager.call_method1("__exit__", (py.None(), py.None(), py.None()))?,
        Err(err) => manager.call_method1(
            "__exit__",
            (err.get_type(py), err.value(py), err.traceback(py)),
        )?,
    };
    result
}
