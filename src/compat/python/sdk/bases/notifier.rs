use pyo3::exceptions::{PyException, PyNotImplementedError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyCFunction, PyDict, PySet, PyTuple};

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

#[pyfunction(signature = (instance, context))]
fn _notify(instance: &Bound<'_, PyAny>, context: &Bound<'_, PyAny>) -> PyResult<()> {
    let _ = (instance, context);
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction]
async fn _async_notify(instance: Py<PyAny>, context: Py<PyAny>) -> PyResult<()> {
    Python::attach(|py| _notify(instance.bind(py), context.bind(py)))
}

#[pyclass(dict, module = "airflow.sdk.bases.notifier")]
struct AsyncNotifyMethod {
    function: Py<PyCFunction>,
}

#[pymethods]
impl AsyncNotifyMethod {
    fn __get__<'py>(
        slf: &Bound<'py, Self>,
        instance: Option<&Bound<'py, PyAny>>,
        _owner: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        match instance {
            Some(instance) => slf
                .py()
                .import("types")?
                .getattr("MethodType")?
                .call1((slf, instance)),
            None => Ok(slf.as_any().clone()),
        }
    }

    fn __call__<'py>(
        &self,
        instance: &Bound<'py, PyAny>,
        context: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.function.bind(instance.py()).call1((instance, context))
    }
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

#[pyfunction(signature = (instance, context=None))]
fn _init(instance: &Bound<'_, PyAny>, context: Option<&Bound<'_, PyAny>>) -> PyResult<()> {
    let py = instance.py();
    notifier_super(instance)?.call_method0("__init__")?;
    let context = context
        .filter(|context| !context.is_none())
        .cloned()
        .unwrap_or_else(|| py.None().into_bound(py));
    _initialize(instance, &context)
}

fn notifier_super<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = instance.py();
    let notifier = py.import(MODULE_PATH)?.getattr("BaseNotifier")?;
    py.import("builtins")?
        .getattr("super")?
        .call1((notifier, instance))
}

#[pyfunction]
fn _update_context<'py>(
    instance: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let field_values = pyo3::types::PyList::empty(instance.py());
    for field in instance.getattr("template_fields")?.try_iter()? {
        let field = field?;
        let name: String = field.extract()?;
        let value = instance.getattr(name.as_str())?;
        field_values.append(pyo3::types::PyTuple::new(instance.py(), [field, value])?)?;
    }
    _merge_context(context, &field_values)?;
    Ok(context.clone())
}

#[pyfunction(signature = (instance, template, context, dag=None))]
fn _render_method<'py>(
    instance: &Bound<'py, PyAny>,
    template: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
    dag: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = instance.py();
    let super_render = notifier_super(instance)?.getattr("_render")?;
    let dag = dag.cloned().unwrap_or_else(|| py.None().into_bound(py));
    _render(&super_render, template, context, &dag)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let namespace = PyDict::new(py);
    let templater = py
        .import("airflow.sdk.definitions._internal.templater")?
        .getattr("Templater")?;
    let logging_mixin = py
        .import("airflow.sdk.definitions._internal.logging_mixin")?
        .getattr("LoggingMixin")?;
    let sequence = py.import("collections.abc")?.getattr("Sequence")?;
    let generic_alias = py.import("types")?.getattr("GenericAlias")?;

    let annotations = PyDict::new(py);
    let str_type = py.get_type::<pyo3::types::PyString>();
    let seq_str = generic_alias.call1((&sequence, PyTuple::new(py, [str_type.as_any()])?))?;
    annotations.set_item("template_fields", seq_str.clone())?;
    annotations.set_item("template_ext", seq_str)?;
    annotations.set_item("context", "Context")?;

    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item(
        "__doc__",
        "Send Airflow notifications through subclass-defined sync or async callbacks.",
    )?;
    namespace.set_item("__annotations__", annotations)?;
    namespace.set_item("template_fields", PyTuple::empty(py))?;
    namespace.set_item("template_ext", PyTuple::empty(py))?;

    let partialmethod = py.import("functools")?.getattr("partialmethod")?;
    for (name, function) in [
        ("__init__", wrap_pyfunction!(_init, module)?),
        (
            "_update_context",
            wrap_pyfunction!(_update_context, module)?,
        ),
        ("_render", wrap_pyfunction!(_render_method, module)?),
        (
            "render_template_fields",
            wrap_pyfunction!(_render_template_fields, module)?,
        ),
        ("notify", wrap_pyfunction!(_notify, module)?),
        ("__call__", wrap_pyfunction!(_call, module)?),
        ("__await__", wrap_pyfunction!(_await_notification, module)?),
    ] {
        namespace.set_item(name, partialmethod.call1((function,))?)?;
    }
    let async_notify = Bound::new(
        py,
        AsyncNotifyMethod {
            function: wrap_pyfunction!(_async_notify, module)?.unbind(),
        },
    )?;
    py.import("inspect")?
        .call_method1("markcoroutinefunction", (&async_notify,))?;
    namespace.set_item("async_notify", async_notify)?;

    let bases = PyTuple::new(py, [&logging_mixin, &templater])?;
    let class = py
        .get_type::<pyo3::types::PyType>()
        .call1(("BaseNotifier", bases, namespace))?;
    module.add("BaseNotifier", class)?;
    module.add("__all__", vec!["BaseNotifier"])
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
