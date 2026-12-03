use pyo3::exceptions::{PyException, PyNotImplementedError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PySet, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.bases.notifier";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn _initialize(instance: &Bound<'_, PyAny>, context: &Bound<'_, PyAny>) -> PyResult<()> {
    if context.is_truthy()? {
        instance.setattr("context", context)?;
    } else {
        instance.setattr("context", PyDict::new(instance.py()))?;
    }
    instance.call_method0("resolve_template_files")?;
    Ok(())
}

#[pyfunction]
fn _merge_context(context: &Bound<'_, PyAny>, field_values: &Bound<'_, PyAny>) -> PyResult<()> {
    context
        .py()
        .import("airflow.sdk.definitions.context")?
        .getattr("context_merge")?
        .call1((context, field_values))?;
    Ok(())
}

#[pyfunction]
fn _render<'py>(
    render_template: &Bound<'py, PyAny>,
    template: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
    dag: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let dag = if dag.is_truthy()? {
        dag.clone()
    } else {
        context.call_method1("get", ("dag",))?
    };
    render_template.call1((template, context, dag))
}

#[pyfunction(signature = (instance, context, jinja_env=None))]
fn _render_template_fields(
    instance: &Bound<'_, PyAny>,
    context: &Bound<'_, PyAny>,
    jinja_env: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let py = instance.py();
    let dag = context.call_method1("get", ("dag",))?;
    let environment = match jinja_env {
        Some(env) if env.is_truthy()? => env.clone(),
        _ => {
            let kwargs = PyDict::new(py);
            kwargs.set_item("dag", dag)?;
            instance.call_method("get_template_env", (), Some(&kwargs))?
        }
    };
    let fields = instance.getattr("template_fields")?;
    instance.call_method1(
        "_do_render_template_fields",
        (instance, fields, context, environment, PySet::empty(py)?),
    )?;
    Ok(())
}

#[pyfunction]
fn _notify(_instance: &Bound<'_, PyAny>, _context: &Bound<'_, PyAny>) -> PyResult<()> {
    Err(PyNotImplementedError::new_err(()))
}

fn log_dispatch_failure<'py>(
    instance: &Bound<'py, PyAny>,
    result: PyResult<Bound<'py, PyAny>>,
    message: &str,
) -> PyResult<Bound<'py, PyAny>> {
    if let Err(error) = &result
        && error.is_instance_of::<PyException>(instance.py())
    {
        instance
            .getattr("log")?
            .call_method1("error", (message, error.value(instance.py())))?;
    }
    result
}

#[pyfunction(signature = (instance, *args))]
fn _call(instance: &Bound<'_, PyAny>, args: &Bound<'_, PyTuple>) -> PyResult<()> {
    let context = if args.len() == 1 {
        args.get_item(0)?
    } else {
        let context = PyDict::new(instance.py());
        for (index, name) in ["dag", "task_list", "blocking_task_list", "blocking_tis"]
            .into_iter()
            .enumerate()
        {
            context.set_item(name, args.get_item(index)?)?;
        }
        context.into_any()
    };
    instance.call_method1("_update_context", (&context,))?;
    instance.call_method1("render_template_fields", (&context,))?;
    log_dispatch_failure(
        instance,
        instance.call_method1("notify", (&context,)),
        "Failed to send notification (sync): %s",
    )?;
    Ok(())
}

#[pyfunction]
fn _await_notification<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    instance.call_method1("_update_context", (instance.getattr("context")?,))?;
    instance.call_method1("render_template_fields", (instance.getattr("context")?,))?;
    // Python drives the iterator. Like upstream, logging covers obtaining it.
    let result = instance
        .getattr("context")
        .and_then(|context| instance.call_method1("async_notify", (context,)))
        .and_then(|awaitable| awaitable.call_method0("__await__"));
    log_dispatch_failure(instance, result, "Failed to send notification (async): %s")
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let namespace = module.dict();
    for function in [
        wrap_pyfunction!(_initialize, module)?,
        wrap_pyfunction!(_merge_context, module)?,
        wrap_pyfunction!(_render, module)?,
        wrap_pyfunction!(_render_template_fields, module)?,
        wrap_pyfunction!(_notify, module)?,
        wrap_pyfunction!(_call, module)?,
        wrap_pyfunction!(_await_notification, module)?,
    ] {
        module.add_function(function)?;
    }
    module.py().run(
        c"
from __future__ import annotations
from collections.abc import Sequence as _Sequence
from airflow.sdk.definitions._internal.logging_mixin import LoggingMixin as _LoggingMixin
from airflow.sdk.definitions._internal.templater import Templater as _Templater

__all__ = ['BaseNotifier']


class BaseNotifier(_LoggingMixin, _Templater):
    \"\"\"Send Airflow notifications through subclass-defined sync or async callbacks.\"\"\"

    template_fields: _Sequence[str] = ()
    template_ext: _Sequence[str] = ()
    context: Context

    def __init__(self, context: Context | None = None):
        super().__init__()
        _initialize(self, context)

    def _update_context(self, context: Context) -> Context:
        _merge_context(context, ((field, getattr(self, field)) for field in self.template_fields))
        return context

    def _render(self, template, context, dag: DAG | None = None):
        return _render(super()._render, template, context, dag)

    def render_template_fields(self, context: Context, jinja_env: jinja2.Environment | None = None) -> None:
        \"\"\"Render the configured template fields in-place.\"\"\"
        _render_template_fields(self, context, jinja_env)

    async def async_notify(self, context: Context) -> None:
        \"\"\"Send a notification in the triggerer.\"\"\"
        _notify(self, context)

    def notify(self, context: Context) -> None:
        \"\"\"Send a notification in the Dag processor.\"\"\"
        _notify(self, context)

    def __call__(self, *args) -> None:
        _call(self, *args)

    def __await__(self):
        return _await_notification(self)
",
        Some(&namespace),
        None,
    )
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || {
            let module = PyModule::new(py, MODULE_PATH)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            Ok::<_, PyErr>(module.unbind())
        })?
        .bind(py)
        .clone())
}
