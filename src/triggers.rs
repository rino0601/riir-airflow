use std::ffi::CStr;

use pyo3::exceptions::{PyAttributeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PySet, PyString, PyTuple};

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

#[pyfunction]
fn _initialize_trigger(trigger: &Bound<'_, PyAny>) -> PyResult<()> {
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

#[pyfunction]
fn _render_template_fields(
    trigger: &Bound<'_, PyAny>,
    context: &Bound<'_, PyAny>,
    jinja_env: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let env = if jinja_env.is_truthy()? {
        jinja_env.clone()
    } else {
        trigger.call_method0("get_template_env")?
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

#[pyfunction]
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

#[pyfunction]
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

#[pyfunction]
fn _event_repr<'py>(event: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    PyString::new(event.py(), "TriggerEvent<{!r}>")
        .call_method1("format", (event.getattr("payload")?,))
}

#[pyfunction]
fn _task_end_fields<'py>(
    event: &Bound<'py, PyAny>,
    kwargs: &Bound<'py, PyDict>,
) -> PyResult<(Bound<'py, PyString>, Bound<'py, PyAny>)> {
    if kwargs.contains("payload")? {
        return Err(PyValueError::new_err(
            "Param 'payload' not supported for this class.",
        ));
    }
    let default = event
        .getattr("__pydantic_fields__")?
        .get_item("task_instance_state")?
        .getattr("default")?;
    let state = kwargs.call_method1("pop", ("task_instance_state", default))?;
    Ok((state.str()?, state))
}

#[pyfunction]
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

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(_initialize_trigger, module)?)?;
    module.add_function(wrap_pyfunction!(_task_instance, module)?)?;
    module.add_function(wrap_pyfunction!(_task, module)?)?;
    module.add_function(wrap_pyfunction!(_set_task_instance, module)?)?;
    module.add_function(wrap_pyfunction!(_render_template_fields, module)?)?;
    module.add_function(wrap_pyfunction!(_trigger_repr, module)?)?;
    module.add_function(wrap_pyfunction!(_event_trigger_hash, module)?)?;
    module.add_function(wrap_pyfunction!(_event_repr, module)?)?;
    module.add_function(wrap_pyfunction!(_task_end_fields, module)?)?;
    module.add_function(wrap_pyfunction!(_serialize_task_end, module)?)?;
    module.add_function(wrap_pyfunction!(trigger_event_discriminator, module)?)?;
    // Python defines the ABC, dataclass, Pydantic models and async descriptors
    // in the replacement module so that existing subclasses keep their MRO.
    let declarations =
        CStr::from_bytes_with_nul(concat!(include_str!("triggers/types.py"), "\0").as_bytes())
            .expect("trigger declarations contain no NUL bytes");
    module.py().run(declarations, Some(&module.dict()), None)
}
