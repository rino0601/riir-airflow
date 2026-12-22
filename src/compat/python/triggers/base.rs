use pyo3::exceptions::{
    PyAttributeError, PyNotImplementedError, PyStopAsyncIteration, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyCFunction, PyDict, PySet, PyString, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.triggers.base";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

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

fn attribute_or_none<'py>(obj: &Bound<'py, PyAny>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    match obj.getattr(name) {
        Err(error) if error.is_instance_of::<PyAttributeError>(obj.py()) => {
            Ok(obj.py().None().into_bound(obj.py()))
        }
        result => result,
    }
}

#[pyfunction(name = "__init__", signature = (trigger, /, **_kwargs))]
fn _initialize_trigger(
    trigger: &Bound<'_, PyAny>,
    _kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    trigger_super(trigger, "BaseTrigger")?.call_method0("__init__")?;
    let py = trigger.py();
    for name in ["_task_instance", "trigger_id"] {
        trigger.setattr(name, py.None())?;
    }
    for name in ["template_fields", "template_ext"] {
        trigger.setattr(name, PyTuple::empty(py))?;
    }
    trigger.setattr("task_id", py.None())
}

#[pyfunction]
fn _task_instance<'py>(trigger: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    attribute_or_none(trigger, "_task_instance")
}

#[pyfunction]
fn _task<'py>(trigger: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let instance = trigger.getattr("task_instance")?;
    if instance.is_truthy()? {
        return attribute_or_none(&instance, "task");
    }
    Ok(trigger.py().None().into_bound(trigger.py()))
}

fn trigger_kwarg_keys<'py>(task: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PySet>> {
    let py = task.py();
    let args = attribute_or_none(task, "start_trigger_args")?;
    if !args.is_truthy()? {
        return Ok(PySet::empty(py)?);
    }
    let mut raw = args.getattr("trigger_kwargs")?;
    if let Ok(dict) = raw.cast::<PyDict>() {
        let encoding = py
            .import("airflow.serialization.enums")?
            .getattr("Encoding")?;
        if dict.contains(encoding.getattr("TYPE")?)? {
            raw = dict
                .get_item(encoding.getattr("VAR")?)?
                .unwrap_or_else(|| py.None().into_bound(py));
        }
    }
    if !raw.is_truthy()? {
        return Ok(PySet::empty(py)?);
    }
    let keys = raw.call_method0("keys")?;
    py.import("builtins")?
        .getattr("set")?
        .call1((keys,))?
        .cast_into::<PySet>()
        .map_err(Into::into)
}

#[pyfunction]
fn _set_task_instance(trigger: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = trigger.py();
    trigger.setattr("_task_instance", value)?;
    let instance = trigger.getattr("task_instance")?;
    if instance.is_truthy()? {
        trigger.setattr("task_id", instance.getattr("task_id")?)?;
    }
    let task = trigger.getattr("task")?;
    if task.is_truthy()? {
        trigger.setattr("template_ext", task.getattr("template_ext")?)?;
        let keys = trigger_kwarg_keys(&task)?;
        let mut fields = Vec::new();
        if !keys.is_empty() {
            for field in task.getattr("template_fields")?.try_iter()? {
                let field = field?;
                if keys.contains(&field)? && trigger.hasattr(field.cast::<PyString>()?)? {
                    fields.push(field);
                }
            }
        }
        trigger.setattr("template_fields", PyTuple::new(py, fields)?)?;
    }
    Ok(())
}

#[pyfunction(name = "render_template_fields", signature = (trigger, context, jinja_env=None))]
fn _render_template_fields(
    trigger: &Bound<'_, PyAny>,
    context: &Bound<'_, PyAny>,
    jinja_env: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let env = match jinja_env {
        Some(env) if env.is_truthy()? => env.clone(),
        _ => trigger.call_method0("get_template_env")?,
    };
    trigger.call_method1(
        "_do_render_template_fields",
        (
            trigger,
            trigger.getattr("template_fields")?,
            context,
            env,
            PySet::empty(trigger.py())?,
        ),
    )?;
    Ok(())
}

#[pyfunction(name = "repr")]
fn _trigger_repr<'py>(
    classpath: &Bound<'py, PyAny>,
    kwargs: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = classpath.py();
    let pair_format = PyString::new(py, "{}={}");
    let mut pairs = Vec::new();
    for entry in kwargs.call_method0("items")?.try_iter()? {
        let (key, value): (Bound<'_, PyAny>, Bound<'_, PyAny>) = entry?.extract()?;
        pairs.push(pair_format.call_method1("format", (key, value))?);
    }
    let fields = PyString::new(py, ", ").call_method1("join", (PyTuple::new(py, pairs)?,))?;
    PyString::new(py, "<{} {}>").call_method1("format", (classpath, fields))
}

#[pyfunction(name = "hash")]
fn _event_trigger_hash(classpath: &Bound<'_, PyAny>, kwargs: &Bound<'_, PyAny>) -> PyResult<isize> {
    let py = classpath.py();
    let trigger = PyDict::new(py);
    trigger.set_item("classpath", classpath)?;
    trigger.set_item("kwargs", kwargs)?;
    let normalized = py
        .import("airflow.serialization.encoders")?
        .getattr("encode_trigger")?
        .call1((trigger,))?
        .get_item("kwargs")?;
    let serialized = py
        .import("airflow.serialization.serialized_objects")?
        .getattr("BaseSerialization")?
        .call_method1("serialize", (normalized,))?;
    let encoded = py
        .import("json")?
        .call_method1("dumps", (serialized,))?
        .call_method1("encode", ("utf-8",))?;
    PyTuple::new(py, [classpath.clone(), encoded])?.hash()
}

#[pyfunction(name = "__repr__")]
fn _event_repr<'py>(event: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    PyString::new(event.py(), "TriggerEvent<{!r}>")
        .call_method1("format", (event.getattr("payload")?,))
}

#[pyfunction(name = "__eq__")]
fn event_eq(event: &Bound<'_, PyAny>, other: &Bound<'_, PyAny>) -> PyResult<bool> {
    Ok(event.get_type().is(other.get_type())
        && event.getattr("__dict__")?.eq(other.getattr("__dict__")?)?)
}

#[pyfunction]
fn event_json_default<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = value.py();
    if value.is_instance(&py.import("datetime")?.getattr("date")?)? {
        return value
            .call_method0("isoformat")?
            .call_method1("replace", ("+00:00", "Z"));
    }
    if value.is_instance(&py.import("uuid")?.getattr("UUID")?)? {
        return Ok(value.str()?.into_any());
    }
    if value.is_instance(&py.import("enum")?.getattr("Enum")?)? {
        return value.getattr("value");
    }
    Err(PyTypeError::new_err("Unsupported event JSON value"))
}

fn event_data<'py>(
    event: &Bound<'py, PyAny>,
    exclude_none: bool,
    exclude_defaults: bool,
) -> PyResult<Bound<'py, PyDict>> {
    if event.hasattr("ser_model")? {
        return _serialize_task_end(event);
    }
    let data = PyDict::new(event.py());
    let payload = event.getattr("payload")?;
    if !payload.is_none() || !(exclude_none || exclude_defaults) {
        data.set_item("payload", payload)?;
    }
    Ok(data)
}

#[pyfunction(signature=(event, /, *,exclude_none=false,exclude_defaults=false,ensure_ascii=false,indent=None,**_options))]
fn model_dump_json<'py>(
    event: &Bound<'py, PyAny>,
    exclude_none: bool,
    exclude_defaults: bool,
    ensure_ascii: bool,
    indent: Option<usize>,
    _options: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = event.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("ensure_ascii", ensure_ascii)?;
    if let Some(indent) = indent {
        kwargs.set_item("indent", indent)?;
    } else {
        kwargs.set_item("separators", (",", ":"))?;
    }
    kwargs.set_item("default", wrap_pyfunction!(event_json_default, py)?)?;
    let data = event_data(event, exclude_none, exclude_defaults)?;
    py.import("json")?
        .call_method("dumps", (data,), Some(&kwargs))
}

#[pyfunction(signature=(event, /, *,mode="python",exclude_none=false,exclude_defaults=false,**_options))]
fn model_dump<'py>(
    event: &Bound<'py, PyAny>,
    mode: &str,
    exclude_none: bool,
    exclude_defaults: bool,
    _options: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    if mode == "json" {
        let encoded = model_dump_json(event, exclude_none, exclude_defaults, false, None, None)?;
        return event.py().import("json")?.call_method1("loads", (encoded,));
    }
    Ok(event_data(event, exclude_none, exclude_defaults)?.into_any())
}

#[pyfunction]
fn model_validate<'py>(
    cls: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if value.is_instance(cls)? {
        return Ok(value.clone());
    }
    let data = value
        .cast::<PyDict>()
        .map_err(|_| PyValueError::new_err("Expected an event dictionary"))?;
    cls.call((), Some(data))
}

#[pyfunction]
fn model_validate_json<'py>(
    cls: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    model_validate(
        cls,
        &cls.py().import("json")?.call_method1("loads", (value,))?,
    )
}

// Only external consumers request these schemas. Both callbacks are the same
// native methods used by direct Python callers.
fn event_schema<'py>(cls: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let py = cls.py();
    let schema = PyDict::new(py);
    let validator = PyDict::new(py);
    validator.set_item("type", "no-info")?;
    validator.set_item("function", cls.getattr("model_validate")?)?;
    schema.set_item("type", "function-plain")?;
    schema.set_item("function", validator)?;
    let serializer = PyDict::new(py);
    serializer.set_item("type", "function-plain")?;
    serializer.set_item("function", cls.getattr("model_dump")?)?;
    schema.set_item("serialization", serializer)?;
    Ok(schema)
}

#[pyfunction]
fn __get_pydantic_core_schema__<'py>(
    cls: &Bound<'py, PyAny>,
    _source: &Bound<'py, PyAny>,
    _handler: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    event_schema(cls)
}

#[pyclass(frozen)]
struct EventUnion;

#[pymethods]
impl EventUnion {
    fn __get_pydantic_core_schema__<'py>(
        &self,
        source: &Bound<'py, PyAny>,
        _handler: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let py = source.py();
        let schema = PyDict::new(py);
        schema.set_item("type", "tagged-union")?;
        schema.set_item(
            "discriminator",
            py.import(MODULE_PATH)?
                .getattr("trigger_event_discriminator")?,
        )?;
        let choices = PyDict::new(py);
        for cls in source.getattr("__args__")?.try_iter()? {
            let cls = cls?;
            let tag = attribute_or_none(&cls, "task_instance_state")?;
            if tag.is_none() {
                choices.set_item("_event_", event_schema(&cls)?)?;
            } else {
                choices.set_item(tag, event_schema(&cls)?)?;
            }
        }
        schema.set_item("choices", choices)?;
        Ok(schema)
    }
}

#[pyfunction(name = "ser_model", text_signature = "(self)")]
fn _serialize_task_end<'py>(event: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let serialized = PyDict::new(event.py());
    for field in ["task_instance_state", "xcoms"] {
        serialized.set_item(field, event.getattr(field)?)?;
    }
    Ok(serialized)
}

#[pyfunction(pass_module)]
fn trigger_event_discriminator<'py>(
    module: &Bound<'py, PyModule>,
    v: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = v.py();
    if v.is_instance_of::<PyDict>() {
        return v.call_method1("get", ("task_instance_state", "_event_"));
    }
    if v.is_instance(&module.getattr("TriggerEvent")?)? {
        return match v.getattr("task_instance_state") {
            Err(error) if error.is_instance_of::<PyAttributeError>(py) => {
                Ok(PyString::new(py, "_event_").into_any())
            }
            result => result,
        };
    }
    Ok(py.None().into_bound(py))
}

fn trigger_super<'py>(instance: &Bound<'py, PyAny>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let py = instance.py();
    let class = py.import(MODULE_PATH)?.getattr(name)?;
    py.import("builtins")?
        .getattr("super")?
        .call1((class, instance))
}

// Python binds the native callback just as it binds an instance method.
// Keeping the descriptor on class access also exposes ABC and coroutine metadata.
#[pyclass(dict, module = "airflow.triggers.base")]
struct TriggerMethod {
    function: Py<PyCFunction>,
}

#[pymethods]
impl TriggerMethod {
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

    #[pyo3(signature = (*args, **kwargs))]
    fn __call__<'py>(
        &self,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.function.bind(args.py()).call(args, kwargs)
    }
}

fn method(function: Bound<'_, PyCFunction>) -> PyResult<Bound<'_, TriggerMethod>> {
    let descriptor = Bound::new(
        function.py(),
        TriggerMethod {
            function: function.clone().unbind(),
        },
    )?;
    for name in ["__name__", "__doc__", "__module__"] {
        descriptor.setattr(name, function.getattr(name)?)?;
    }
    descriptor.setattr("__wrapped__", function)?;
    Ok(descriptor)
}

#[pyfunction(name = "_set_context")]
fn set_context(trigger: &Bound<'_, PyAny>, context: &Bound<'_, PyAny>) {
    let _ = (trigger, context);
}

#[pyfunction(name = "serialize")]
fn serialize(trigger: &Bound<'_, PyAny>) -> PyResult<()> {
    let _ = trigger;
    Err(PyNotImplementedError::new_err(
        "Triggers must implement serialize()",
    ))
}

#[pyfunction(name = "__repr__")]
fn base_repr<'py>(trigger: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let (classpath, kwargs): (Bound<'_, PyAny>, Bound<'_, PyAny>) =
        trigger.call_method0("serialize")?.extract()?;
    trigger.call_method1("repr", (classpath, kwargs))
}

#[pyfunction(name = "cleanup")]
async fn cleanup(trigger: Py<PyAny>) {
    let _ = trigger;
}

#[pyfunction(name = "on_kill")]
async fn on_kill(trigger: Py<PyAny>) {
    let _ = trigger;
}

// The default async generators contain no events. Their error is raised on
// iteration, and a subsequent iteration observes ordinary exhaustion.
#[pyclass(module = "airflow.triggers.base")]
struct UnsupportedStream {
    message: Option<String>,
}

#[pymethods]
impl UnsupportedStream {
    fn __aiter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __anext__(slf: Bound<'_, Self>) -> PyResult<Bound<'_, PyAny>> {
        slf.call_method1("asend", (slf.py().None(),))
    }

    async fn asend(slf: Py<Self>, value: Py<PyAny>) -> PyResult<()> {
        Python::attach(|py| {
            let mut stream = slf.bind(py).borrow_mut();
            if stream.message.is_some() && !value.bind(py).is_none() {
                return Err(PyTypeError::new_err(
                    "can't send non-None value to a just-started async generator",
                ));
            }
            match stream.message.take() {
                Some(message) => Err(PyNotImplementedError::new_err(message)),
                None => Err(PyStopAsyncIteration::new_err(())),
            }
        })
    }

    async fn aclose(slf: Py<Self>) {
        Python::attach(|py| slf.bind(py).borrow_mut().message = None);
    }

    async fn athrow(slf: Py<Self>, exception: Py<PyAny>) -> PyResult<()> {
        Python::attach(|py| {
            if slf.bind(py).borrow_mut().message.take().is_some() {
                return Err(PyErr::from_value(exception.into_bound(py)));
            }
            Ok(())
        })
    }
}

fn unsupported_stream(py: Python<'_>, message: String) -> PyResult<Bound<'_, UnsupportedStream>> {
    Bound::new(
        py,
        UnsupportedStream {
            message: Some(message),
        },
    )
}

#[pyfunction]
fn run<'py>(trigger: &Bound<'py, PyAny>) -> PyResult<Bound<'py, UnsupportedStream>> {
    unsupported_stream(trigger.py(), "Triggers must implement run()".into())
}

#[pyfunction(name = "__init__", signature = (trigger, /, *, queue=None, **kwargs))]
fn initialize_event_trigger(
    trigger: &Bound<'_, PyAny>,
    queue: Option<&Bound<'_, PyAny>>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let py = trigger.py();
    trigger_super(trigger, "BaseEventTrigger")?.call_method("__init__", (), kwargs)?;
    trigger.setattr("asset_state_store", py.None())?;
    trigger.setattr(
        "queue",
        queue.cloned().unwrap_or_else(|| py.None().into_bound(py)),
    )
}

#[pyfunction]
fn shared_stream_key(trigger: &Bound<'_, PyAny>) {
    let _ = trigger;
}

#[pyfunction]
fn open_shared_stream<'py>(
    cls: &Bound<'py, PyType>,
    kwargs: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, UnsupportedStream>> {
    let _ = kwargs;
    unsupported_stream(
        cls.py(),
        format!(
            "{} declares a shared_stream_key but does not implement open_shared_stream",
            cls.name()?
        ),
    )
}

#[pyfunction]
fn create_shared_stream_producer(
    cls: &Bound<'_, PyType>,
    kwargs: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let _ = kwargs;
    Err(PyNotImplementedError::new_err(format!(
        "{} does not implement create_shared_stream_producer",
        cls.name()?
    )))
}

#[pyfunction]
fn filter_shared_stream<'py>(
    trigger: &Bound<'py, PyAny>,
    shared_stream: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, UnsupportedStream>> {
    let _ = shared_stream;
    unsupported_stream(
        trigger.py(),
        format!(
            "{} declares a shared_stream_key but does not implement filter_shared_stream",
            trigger.get_type().name()?
        ),
    )
}

#[pyfunction(name = "__init__", signature = (event, /, payload, **kwargs))]
fn initialize_event(
    event: &Bound<'_, PyAny>,
    payload: &Bound<'_, PyAny>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let _ = kwargs;
    event.setattr("payload", payload)
}

#[pyfunction(name = "__init__", signature = (event, /, *, xcoms=None, **kwargs))]
fn initialize_task_end(
    event: &Bound<'_, PyAny>,
    xcoms: Option<&Bound<'_, PyAny>>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let py = event.py();
    let kwargs = kwargs.map_or_else(|| Ok(PyDict::new(py)), PyDictMethods::copy)?;
    if kwargs.contains("payload")? {
        return Err(PyValueError::new_err(
            "Param 'payload' not supported for this class.",
        ));
    }
    let state = match kwargs.get_item("task_instance_state")? {
        Some(value) => value,
        None => attribute_or_none(event, "task_instance_state")?,
    };
    let state = py
        .import("airflow.utils.state")?
        .getattr("TaskInstanceState")?
        .call1((state,))?;
    event.setattr("payload", state.str()?)?;
    event.setattr("task_instance_state", state)?;
    // Airflow assigns xcoms after initialization, preserving the supplied object.
    event.setattr(
        "xcoms",
        xcoms.cloned().unwrap_or_else(|| py.None().into_bound(py)),
    )
}

fn namespace<'py>(py: Python<'py>, doc: &str) -> PyResult<Bound<'py, PyDict>> {
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__doc__", doc)?;
    Ok(namespace)
}

fn add_class<'py>(
    module: &Bound<'py, PyModule>,
    name: &str,
    bases: &[Bound<'py, PyAny>],
    namespace: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let class = py
        .get_type::<PyType>()
        .call1((name, PyTuple::new(py, bases)?, namespace))?;
    module.add(name, &class)?;
    Ok(class)
}

fn register_trigger_args(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let typing = py.import("typing")?;
    let builtins = py.import("builtins")?;
    let string = builtins.getattr("str")?;
    let optional = typing.getattr("Optional")?;
    let mapping = builtins
        .getattr("dict")?
        .get_item((&string, typing.getattr("Any")?))?;
    let optional_mapping = optional.get_item(mapping)?;
    let optional_timeout = optional.get_item(py.import("datetime")?.getattr("timedelta")?)?;
    let fields = [
        ("trigger_cls", &string),
        ("next_method", &string),
        ("trigger_kwargs", &optional_mapping),
        ("next_kwargs", &optional_mapping),
        ("timeout", &optional_timeout),
    ];
    let options = PyDict::new(py);
    options.set_item(
        "namespace",
        namespace(
            py,
            "Arguments required to start task execution from the triggerer.",
        )?,
    )?;
    options.set_item("module", MODULE_PATH)?;
    let fields = fields
        .into_iter()
        .enumerate()
        .map(|(index, (name, field))| {
            if index < 2 {
                (name, field).into_pyobject(py)
            } else {
                (name, field, py.None()).into_pyobject(py)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let args = py.import("dataclasses")?.call_method(
        "make_dataclass",
        ("StartTriggerArgs", fields),
        Some(&options),
    )?;
    module.add("StartTriggerArgs", args)
}

fn register_trigger_classes(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let abc = py.import("abc")?;
    let builtins = py.import("builtins")?;
    let staticmethod = builtins.getattr("staticmethod")?;
    let classmethod = builtins.getattr("classmethod")?;
    let property = builtins.getattr("property")?;
    let inspect = py.import("inspect")?;
    let base = namespace(
        py,
        "Base class for triggers passed by an operator to the triggerer.",
    )?;
    base.set_item("trigger_queue_inherited_from_task", true)?;
    base.set_item("queue", py.None())?;
    let annotations = PyDict::new(py);
    annotations.set_item(
        "trigger_queue_inherited_from_task",
        builtins.getattr("bool")?,
    )?;
    annotations.set_item(
        "queue",
        py.import("typing")?
            .getattr("Optional")?
            .get_item(builtins.getattr("str")?)?,
    )?;
    base.set_item("__annotations__", annotations)?;
    for function in [
        wrap_pyfunction!(_initialize_trigger, module)?,
        wrap_pyfunction!(set_context, module)?,
        wrap_pyfunction!(_render_template_fields, module)?,
        wrap_pyfunction!(base_repr, module)?,
    ] {
        base.set_item(function.getattr("__name__")?, method(function)?)?;
    }
    for function in [
        wrap_pyfunction!(serialize, module)?,
        wrap_pyfunction!(run, module)?,
    ] {
        base.set_item(
            function.getattr("__name__")?,
            abc.call_method1("abstractmethod", (method(function)?,))?,
        )?;
    }
    for function in [
        wrap_pyfunction!(cleanup, module)?,
        wrap_pyfunction!(on_kill, module)?,
    ] {
        base.set_item(
            function.getattr("__name__")?,
            inspect.call_method1("markcoroutinefunction", (method(function)?,))?,
        )?;
    }
    base.set_item("task", property.call1((wrap_pyfunction!(_task, module)?,))?)?;
    base.set_item(
        "task_instance",
        property.call1((
            wrap_pyfunction!(_task_instance, module)?,
            wrap_pyfunction!(_set_task_instance, module)?,
        ))?,
    )?;
    base.set_item(
        "repr",
        staticmethod.call1((wrap_pyfunction!(_trigger_repr, module)?,))?,
    )?;
    let base_trigger = add_class(
        module,
        "BaseTrigger",
        &[
            abc.getattr("ABC")?,
            py.import("airflow.sdk.definitions._internal.templater")?
                .getattr("Templater")?,
            py.import("airflow.utils.log.logging_mixin")?
                .getattr("LoggingMixin")?,
        ],
        &base,
    )?;

    let event = namespace(
        py,
        "Base class for triggers that schedule DAGs based on external events.",
    )?;
    event.set_item("trigger_queue_inherited_from_task", false)?;
    for function in [
        wrap_pyfunction!(initialize_event_trigger, module)?,
        wrap_pyfunction!(shared_stream_key, module)?,
        wrap_pyfunction!(filter_shared_stream, module)?,
    ] {
        event.set_item(function.getattr("__name__")?, method(function)?)?;
    }
    for function in [
        wrap_pyfunction!(open_shared_stream, module)?,
        wrap_pyfunction!(create_shared_stream_producer, module)?,
    ] {
        event.set_item(
            function.getattr("__name__")?,
            classmethod.call1((function,))?,
        )?;
    }
    event.set_item(
        "hash",
        staticmethod.call1((wrap_pyfunction!(_event_trigger_hash, module)?,))?,
    )?;
    add_class(module, "BaseEventTrigger", &[base_trigger], &event)?;
    Ok(())
}

fn register_event_models(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let typing = py.import("typing")?;
    let classmethod = py.import("builtins")?.getattr("classmethod")?;
    let state = py
        .import("airflow.utils.state")?
        .getattr("TaskInstanceState")?;

    let event = namespace(
        py,
        "An event with a payload that can be serialized by Airflow.",
    )?;
    let annotations = PyDict::new(py);
    annotations.set_item("payload", typing.getattr("Any")?)?;
    event.set_item("__annotations__", annotations)?;
    event.set_item("payload", py.None())?;
    event.set_item(
        "__init__",
        method(wrap_pyfunction!(initialize_event, module)?)?,
    )?;
    event.set_item("__repr__", method(wrap_pyfunction!(_event_repr, module)?)?)?;
    for function in [
        wrap_pyfunction!(event_eq, module)?,
        wrap_pyfunction!(model_dump, module)?,
        wrap_pyfunction!(model_dump_json, module)?,
    ] {
        event.set_item(function.getattr("__name__")?, method(function)?)?;
    }
    for function in [
        wrap_pyfunction!(model_validate, module)?,
        wrap_pyfunction!(model_validate_json, module)?,
        wrap_pyfunction!(__get_pydantic_core_schema__, module)?,
    ] {
        event.set_item(
            function.getattr("__name__")?,
            classmethod.call1((function,))?,
        )?;
    }
    let trigger_event = add_class(module, "TriggerEvent", &[], &event)?;

    let end_event = namespace(py, "End the deferred task without resuming it on a worker.")?;
    let annotations = PyDict::new(py);
    annotations.set_item("task_instance_state", &state)?;
    let xcoms = py
        .get_type::<PyDict>()
        .get_item((py.get_type::<PyString>(), typing.getattr("Any")?))?;
    annotations.set_item("xcoms", typing.getattr("Optional")?.get_item(xcoms)?)?;
    end_event.set_item("__annotations__", annotations)?;
    end_event.set_item("xcoms", py.None())?;
    end_event.set_item(
        "__init__",
        method(wrap_pyfunction!(initialize_task_end, module)?)?,
    )?;
    end_event.set_item(
        "ser_model",
        method(wrap_pyfunction!(_serialize_task_end, module)?)?,
    )?;
    let base_end = add_class(
        module,
        "BaseTaskEndEvent",
        std::slice::from_ref(&trigger_event),
        &end_event,
    )?;

    let annotated = typing.getattr("Annotated")?;
    let mut variants = vec![trigger_event];
    for (name, outcome, doc) in [
        ("TaskSuccessEvent", "SUCCESS", "End the task successfully."),
        ("TaskFailedEvent", "FAILED", "End the task with failure."),
        (
            "TaskSkippedEvent",
            "SKIPPED",
            "End the task in the skipped state.",
        ),
    ] {
        let default = state.getattr(outcome)?;
        let event = namespace(py, doc)?;
        let annotations = PyDict::new(py);
        annotations.set_item("task_instance_state", &state)?;
        event.set_item("__annotations__", annotations)?;
        event.set_item("task_instance_state", &default)?;
        let class = add_class(module, name, std::slice::from_ref(&base_end), &event)?;
        variants.push(class);
    }

    let union = typing
        .getattr("Union")?
        .get_item(PyTuple::new(py, variants)?)?;
    let discriminator = wrap_pyfunction!(trigger_event_discriminator, module)?;
    let metadata = Bound::new(py, EventUnion)?;
    module.add_function(discriminator)?;
    module.add(
        "DiscrimatedTriggerEvent",
        annotated.get_item((union, metadata))?,
    )
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    register_trigger_args(module)?;
    register_trigger_classes(module)?;
    register_event_models(module)
}
