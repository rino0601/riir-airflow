use pyo3::exceptions::{PyException, PyTypeError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyIterator, PyList, PyString, PyTuple, PyType};

use crate::compat::async_support::{
    AsyncMethods, AsyncStep, Operation, OperationCall, later, run_async, run_sync,
};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.variable";
const COMMS_PATH: &str = "airflow.sdk.execution_time.comms";
const EXCEPTIONS_PATH: &str = "airflow.sdk.exceptions";
const BACKEND_ERROR: &str =
    "Unable to retrieve variable from secrets backend (%s). Checking subsequent secrets backend.";
const PAGE_SIZE: usize = 1000;

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

fn fields<'py>(
    py: Python<'py>,
    entries: &[(&str, &Bound<'py, PyAny>)],
) -> PyResult<Bound<'py, PyDict>> {
    let fields = PyDict::new(py);
    for (name, value) in entries {
        fields.set_item(name, value)?;
    }
    Ok(fields)
}

fn cache(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("airflow.sdk.execution_time.cache")?
        .getattr("SecretCache")
}

fn backends(py: Python<'_>) -> PyResult<Bound<'_, PyIterator>> {
    py.import("airflow.sdk.execution_time.supervisor")?
        .call_method0("ensure_secrets_backend_loaded")?
        .try_iter()
}

fn supervisor(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("airflow.sdk.execution_time.task_runner")?
        .getattr("SUPERVISOR_COMMS")
}

fn runtime_error(response: Bound<'_, PyAny>) -> PyResult<PyErr> {
    let error = response
        .py()
        .import(EXCEPTIONS_PATH)?
        .getattr("AirflowRuntimeError")?
        .call1((response,))?;
    Ok(PyErr::from_value(error))
}

fn not_found(key: &Bound<'_, PyAny>, local: bool) -> PyResult<PyErr> {
    let py = key.py();
    let detail = PyDict::new(py);
    detail.set_item("message", format!("Variable {} not found", key.str()?))?;
    let error = py
        .import(EXCEPTIONS_PATH)?
        .getattr("ErrorType")?
        .getattr("VARIABLE_NOT_FOUND")?;
    let response = if local {
        py.import("types")?.getattr("SimpleNamespace")?
    } else {
        py.import(COMMS_PATH)?.getattr("ErrorResponse")?
    };
    runtime_error(response.call(
        (),
        Some(&fields(
            py,
            &[("error", &error), ("detail", detail.as_any())],
        )?),
    )?)
}

fn cache_value<'py>(key: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let cache = cache(key.py())?;
    match cache.call_method1("get_variable", (key,)) {
        Err(error) if error.matches(key.py(), cache.getattr("NotPresentException")?)? => {
            Ok(key.py().None().into_bound(key.py()))
        }
        result => result,
    }
}

type Step = Operation<Call>;

enum Call {
    Backend {
        backend: Py<PyAny>,
        key: Py<PyAny>,
        read: bool,
    },
    Mask {
        value: Py<PyAny>,
        name: Option<Py<PyAny>>,
    },
    Send {
        channel: Py<PyAny>,
        message: Py<PyAny>,
    },
}

impl OperationCall for Call {
    fn invoke(&self, py: Python<'_>, asynchronous: bool) -> PyResult<Py<PyAny>> {
        let result = match self {
            Self::Backend { backend, key, read } => {
                let backend = backend.bind(py);
                let kwargs = fields(py, &[("key", key.bind(py))])?;
                if asynchronous {
                    let method = if *read {
                        backend.getattr_opt("aget_variable")?
                    } else {
                        None
                    };
                    match method.filter(|method| !method.is_none()) {
                        Some(method) => method.call((), Some(&kwargs))?,
                        None => py.import("asyncio")?.call_method(
                            "to_thread",
                            (backend.getattr("get_variable")?,),
                            Some(&kwargs),
                        )?,
                    }
                } else {
                    backend.call_method("get_variable", (), Some(&kwargs))?
                }
            }
            Self::Mask { value, name } => {
                let log = py.import("airflow.sdk.log")?;
                let method = if asynchronous {
                    "amask_secret"
                } else {
                    "mask_secret"
                };
                match name {
                    Some(name) => log.call_method1(method, (value, name))?,
                    None => log.call_method1(method, (value,))?,
                }
            }
            Self::Send { channel, message } => {
                let method = if asynchronous { "asend" } else { "send" };
                channel.bind(py).call_method1(method, (message,))?
            }
        };
        Ok(result.unbind())
    }
}

fn mask(value: &Py<PyAny>, name: Option<Py<PyAny>>, py: Python<'_>) -> Call {
    Call::Mask {
        value: value.clone_ref(py),
        name,
    }
}

fn deserialize(value: &Py<PyAny>, key: &Py<PyAny>, py: Python<'_>) -> PyResult<Step> {
    let decoded = py.import("json")?.call_method1("loads", (value,))?;
    let name = if decoded.is_instance_of::<PyString>() || decoded.is_instance_of::<PyList>() {
        Some(key.clone_ref(py))
    } else if decoded.is_instance_of::<PyDict>() {
        None
    } else {
        return Ok(Step::Done(decoded.unbind()));
    };
    let decoded = decoded.unbind();
    Ok(later(mask(&decoded, name, py), move |_, result| {
        result?;
        Ok(Step::Done(decoded))
    }))
}

pub(crate) fn fernet_keys(py: Python<'_>) -> PyResult<String> {
    py.import("airflow.configuration")?
        .getattr("conf")?
        .call_method1("get", ("core", "fernet_key"))?
        .extract()
}

struct Lookup {
    local: Option<Py<super::dag::InlineTaskInstance>>,
    key: Py<PyAny>,
    default: Option<Py<PyAny>>,
    deserialize_json: bool,
}

impl Lookup {
    fn start(self, py: Python<'_>) -> PyResult<Step> {
        if self.local.is_some() {
            let backends = py
                .import("airflow.sdk.configuration")?
                .call_method1("ensure_secrets_loaded", (PyList::empty(py),))?;
            return self.next(backends.try_iter()?.unbind(), py);
        }
        let value = cache_value(self.key.bind(py))?;
        if !value.is_none() {
            return Ok(self.finish(value.unbind(), py));
        }
        self.next(backends(py)?.unbind(), py)
    }

    fn finish(&self, value: Py<PyAny>, py: Python<'_>) -> Step {
        let key = self.key.clone_ref(py);
        let deserialize_json = self.deserialize_json;
        later(
            mask(&value, Some(key.clone_ref(py)), py),
            move |py, result| {
                result?;
                if deserialize_json {
                    deserialize(&value, &key, py)
                } else {
                    Ok(Step::Done(value))
                }
            },
        )
    }

    fn local_value(&self, value: Py<PyAny>, py: Python<'_>) -> PyResult<Step> {
        if self.deserialize_json {
            return Ok(Step::Done(
                py.import("json")?.call_method1("loads", (value,))?.unbind(),
            ));
        }
        Ok(Step::Done(value))
    }

    fn next(self, backends: Py<PyIterator>, py: Python<'_>) -> PyResult<Step> {
        let Some(backend) = backends.bind(py).clone().next().transpose()? else {
            if let Some(ti) = &self.local {
                let key = self.key.extract::<String>(py)?;
                let value = py
                    .import("os")?
                    .getattr("environ")?
                    .call_method1("get", (format!("AIRFLOW_VAR_{}", key.to_uppercase()),))?;
                if !value.is_none() {
                    return self.local_value(value.unbind(), py);
                }
                if let Some(value) = ti.borrow(py).0.variable(&key, &fernet_keys(py)?)? {
                    return self.local_value(value.into_pyobject(py)?.into_any().unbind(), py);
                }
                return match self.default {
                    Some(default) => Ok(Step::Done(default)),
                    None => Err(not_found(self.key.bind(py), true)?),
                };
            }
            let Some(default) = self.default else {
                return Err(not_found(self.key.bind(py), false)?);
            };
            return Ok(later(
                mask(&default, Some(self.key), py),
                move |_, result| {
                    result?;
                    Ok(Step::Done(default))
                },
            ));
        };
        let call = Call::Backend {
            backend: backend.clone().unbind(),
            key: self.key.clone_ref(py),
            read: true,
        };
        let backend = backend.unbind();
        Ok(later(call, move |py, result| {
            match result.and_then(|value| self.found(value, py)) {
                Ok(Some(step)) => Ok(self.with_fallback(step, backends, backend)),
                Ok(None) => self.next(backends, py),
                Err(error) => self.on_error(error, backends, backend, py),
            }
        }))
    }

    fn found(&self, value: Py<PyAny>, py: Python<'_>) -> PyResult<Option<Step>> {
        if value.bind(py).is_none() {
            return Ok(None);
        }
        if self.local.is_some() {
            return self.local_value(value, py).map(Some);
        }
        cache(py)?.call_method1("save_variable", (&self.key, &value))?;
        Ok(Some(self.finish(value, py)))
    }

    // In Airflow a backend attempt includes decoding and masking. Cached values
    // are decoded outside this exception handler.
    fn with_fallback(self, step: Step, backends: Py<PyIterator>, backend: Py<PyAny>) -> Step {
        match step {
            Step::Done(_) => step,
            Step::Call(call, resume) => later(call, move |py, result| match resume(py, result) {
                Ok(step) => Ok(self.with_fallback(step, backends, backend)),
                Err(error) => self.on_error(error, backends, backend, py),
            }),
        }
    }

    fn on_error(
        self,
        error: PyErr,
        backends: Py<PyIterator>,
        backend: Py<PyAny>,
        py: Python<'_>,
    ) -> PyResult<Step> {
        let denied = py
            .import(EXCEPTIONS_PATH)?
            .getattr("AirflowSecretsBackendAccessDenied")?;
        if !error.is_instance_of::<PyException>(py) || error.matches(py, denied)? {
            return Err(error);
        }
        log_backend_error(backend.bind(py), &error)?;
        self.next(backends, py)
    }
}

fn log_backend_error(backend: &Bound<'_, PyAny>, error: &PyErr) -> PyResult<()> {
    let py = backend.py();
    let options = fields(py, &[("exc_info", error.value(py).as_any())])?;
    crate::compat::logging::task_logger(py)?.call_method(
        "exception",
        (BACKEND_ERROR, backend.get_type().name()?),
        Some(&options),
    )?;
    Ok(())
}

struct Write {
    channel: Py<PyAny>,
    key: Py<PyAny>,
    value: Py<PyAny>,
    description: Py<PyAny>,
    serialize_json: bool,
}

impl Write {
    fn next(self, backends: Py<PyIterator>, py: Python<'_>) -> PyResult<Step> {
        let execution_backend = py
            .import("airflow.sdk.execution_time.secrets.execution_api")?
            .getattr("ExecutionAPISecretsBackend")?;
        for backend in backends.bind(py).clone() {
            let backend = backend?;
            if backend.is_instance(&execution_backend)? {
                continue;
            }
            let call = Call::Backend {
                backend: backend.clone().unbind(),
                key: self.key.clone_ref(py),
                read: false,
            };
            let backend = backend.unbind();
            return Ok(later(call, move |py, result| {
                match result {
                    Ok(value) if !value.bind(py).is_none() => {
                        let name = backend.bind(py).get_type().name()?;
                        crate::compat::logging::task_logger(py)?.call_method1("warning", (
                            concat!(
                                "The variable %s is defined in the %s secrets backend, which takes ",
                                "precedence over reading from the API Server. The value from the API Server will be ",
                                "updated, but to read it you have to delete the conflicting variable from %s",
                            ),
                            &self.key, &name, &name,
                        ))?;
                    }
                    Ok(_) => {}
                    Err(error) if error.is_instance_of::<PyException>(py) => {
                        log_backend_error(backend.bind(py), &error)?;
                    }
                    Err(error) => return Err(error),
                }
                self.next(backends, py)
            }));
        }
        self.send(py)
    }

    fn send(self, py: Python<'_>) -> PyResult<Step> {
        let mut value = self.value;
        if self.serialize_json {
            let indent = PyDict::new(py);
            indent.set_item("indent", 2)?;
            match py
                .import("json")?
                .call_method("dumps", (&value,), Some(&indent))
            {
                Ok(encoded) => value = encoded.unbind(),
                Err(error) if error.is_instance_of::<PyException>(py) => {
                    let options = fields(py, &[("exc_info", error.value(py).as_any())])?;
                    crate::compat::logging::task_logger(py)?.call_method(
                        "exception",
                        (error.value(py),),
                        Some(&options),
                    )?;
                }
                Err(error) => return Err(error),
            }
        }
        let request = py.import(COMMS_PATH)?.call_method(
            "PutVariable",
            (),
            Some(&fields(
                py,
                &[
                    ("key", self.key.bind(py)),
                    ("value", value.bind(py)),
                    ("description", self.description.bind(py)),
                ],
            )?),
        )?;
        Ok(mutate(self.channel, self.key, request.unbind()))
    }
}

fn mutate(channel: Py<PyAny>, key: Py<PyAny>, message: Py<PyAny>) -> Step {
    later(Call::Send { channel, message }, move |py, result| {
        result?;
        cache(py)?.call_method1("invalidate_variable", (key,))?;
        Ok(Step::Done(py.None()))
    })
}

struct Keys {
    prefix: Py<PyAny>,
    channel: Py<PyAny>,
    keys: Py<PyList>,
}

impl Keys {
    fn page(self, py: Python<'_>) -> PyResult<Step> {
        let comms = py.import(COMMS_PATH)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("prefix", &self.prefix)?;
        kwargs.set_item("limit", PAGE_SIZE)?;
        kwargs.set_item("offset", self.keys.bind(py).len())?;
        let message = comms.call_method("GetVariableKeys", (), Some(&kwargs))?;
        let call = Call::Send {
            channel: self.channel.clone_ref(py),
            message: message.unbind(),
        };
        Ok(later(call, move |py, result| {
            let result = result?.into_bound(py);
            let comms = py.import(COMMS_PATH)?;
            if result.is_instance(&comms.getattr("ErrorResponse")?)? {
                return Err(runtime_error(result)?);
            }
            if !result.is_instance(&comms.getattr("VariableKeysResult")?)? {
                return Err(PyTypeError::new_err(format!(
                    "Unexpected response type for GetVariableKeys: {}",
                    result.get_type().name()?,
                )));
            }
            let keys = result.getattr("keys")?;
            self.keys.bind(py).call_method1("extend", (&keys,))?;
            if keys.len()? < PAGE_SIZE {
                Ok(Step::Done(self.keys.into_any()))
            } else {
                self.page(py)
            }
        }))
    }
}

fn notset(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("airflow.sdk.definitions.param")?
        .getattr("NOTSET")
}

// Keep an omitted default distinct from an explicitly supplied Python None.
struct LookupDefault(Option<Py<PyAny>>);

impl<'a, 'py> FromPyObject<'a, 'py> for LookupDefault {
    type Error = PyErr;

    fn extract(value: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
        let default = if value.is(notset(value.py())?) {
            None
        } else {
            Some(value.to_owned().unbind())
        };
        Ok(Self(default))
    }
}

fn lookup(
    py: Python<'_>,
    key: Py<PyAny>,
    default: LookupDefault,
    deserialize_json: bool,
) -> PyResult<Step> {
    Lookup {
        local: super::dag::current_instance(py)?,
        key,
        default: default.0,
        deserialize_json,
    }
    .start(py)
}

fn write(
    py: Python<'_>,
    key: Py<PyAny>,
    value: Py<PyAny>,
    description: Py<PyAny>,
    serialize_json: bool,
) -> PyResult<Step> {
    if let Some(ti) = super::dag::current_instance(py)? {
        let encoded = if serialize_json {
            let options = PyDict::new(py);
            options.set_item("indent", 2)?;
            py.import("json")?
                .call_method("dumps", (value,), Some(&options))?
        } else {
            value.bind(py).str()?.into_any()
        };
        ti.borrow(py).0.set_variable(
            &key.extract::<String>(py)?,
            encoded.extract()?,
            description.extract(py)?,
            &fernet_keys(py)?,
        )?;
        return Ok(Step::Done(py.None()));
    }
    let write = Write {
        channel: supervisor(py)?.unbind(),
        key,
        value,
        description,
        serialize_json,
    };
    write.next(backends(py)?.unbind(), py)
}

fn list_keys(py: Python<'_>, prefix: Py<PyAny>) -> PyResult<Step> {
    Keys {
        prefix,
        channel: supervisor(py)?.unbind(),
        keys: PyList::empty(py).unbind(),
    }
    .page(py)
}

fn delete_key(py: Python<'_>, key: Py<PyAny>) -> PyResult<Step> {
    let channel = supervisor(py)?.unbind();
    let kwargs = fields(py, &[("key", key.bind(py))])?;
    let message = py
        .import(COMMS_PATH)?
        .call_method("DeleteVariable", (), Some(&kwargs))?;
    Ok(mutate(channel, key, message.unbind()))
}

#[pyfunction(signature = (cls, key, default=LookupDefault(None), deserialize_json=false), text_signature = "(cls, key, default=..., deserialize_json=False)")]
fn get(
    cls: &Bound<'_, PyAny>,
    key: Py<PyAny>,
    default: LookupDefault,
    deserialize_json: bool,
) -> PyResult<Py<PyAny>> {
    let py = cls.py();
    run_sync(py, lookup(py, key, default, deserialize_json)?)
}

#[pyfunction(signature = (cls, key, default=LookupDefault(None), deserialize_json=false), text_signature = "(cls, key, default=..., deserialize_json=False)")]
fn aget<'py>(
    cls: &Bound<'py, PyAny>,
    key: Py<PyAny>,
    default: LookupDefault,
    deserialize_json: bool,
) -> PyResult<AsyncStep<'py>> {
    let py = cls.py();
    run_async(py, lookup(py, key, default, deserialize_json)?)
}

#[pyfunction(signature = (cls, key, value, description=None, serialize_json=false))]
fn set(
    cls: &Bound<'_, PyAny>,
    key: Py<PyAny>,
    value: Py<PyAny>,
    description: Option<Py<PyAny>>,
    serialize_json: bool,
) -> PyResult<()> {
    let py = cls.py();
    run_sync(
        py,
        write(
            py,
            key,
            value,
            description.unwrap_or_else(|| py.None()),
            serialize_json,
        )?,
    )?;
    Ok(())
}

#[pyfunction(signature = (cls, key, value, description=None, serialize_json=false))]
fn aset<'py>(
    cls: &Bound<'py, PyAny>,
    key: Py<PyAny>,
    value: Py<PyAny>,
    description: Option<Py<PyAny>>,
    serialize_json: bool,
) -> PyResult<AsyncStep<'py>> {
    let py = cls.py();
    run_async(
        py,
        write(
            py,
            key,
            value,
            description.unwrap_or_else(|| py.None()),
            serialize_json,
        )?,
    )
}

#[pyclass(frozen, sequence, module = "airflow.sdk.definitions.variable")]
pub(super) struct VariableKeys {
    prefix: Py<PyAny>,
    value: PyOnceLock<Py<PyAny>>,
}

impl VariableKeys {
    pub(super) fn resolve<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let value = self.value.get_or_try_init(py, || {
            run_sync(py, list_keys(py, self.prefix.clone_ref(py))?)
        })?;
        Ok(value.bind(py).clone())
    }
}

#[pymethods]
impl VariableKeys {
    fn __len__(&self, py: Python<'_>) -> PyResult<usize> {
        self.resolve(py)?.len()
    }

    fn __iter__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyIterator>> {
        self.resolve(py)?.try_iter()
    }

    fn __getitem__<'py>(&self, index: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        self.resolve(index.py())?.get_item(index)
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> PyResult<bool> {
        self.resolve(other.py())?.eq(other)
    }
}

/// Return a lazy, cached sequence of metadata database keys with the given prefix.
#[pyfunction(signature = (cls, prefix=None))]
fn keys(cls: &Bound<'_, PyAny>, prefix: Option<Py<PyAny>>) -> VariableKeys {
    VariableKeys {
        prefix: prefix.unwrap_or_else(|| cls.py().None()),
        value: PyOnceLock::new(),
    }
}

/// Return metadata database keys with the given prefix.
#[pyfunction(signature = (cls, prefix=None))]
fn akeys<'py>(cls: &Bound<'py, PyAny>, prefix: Option<Py<PyAny>>) -> PyResult<AsyncStep<'py>> {
    let py = cls.py();
    run_async(py, list_keys(py, prefix.unwrap_or_else(|| py.None()))?)
}

#[pyfunction]
fn delete(cls: &Bound<'_, PyAny>, key: Py<PyAny>) -> PyResult<()> {
    let py = cls.py();
    run_sync(py, delete_key(py, key)?)?;
    Ok(())
}

#[pyfunction]
fn adelete<'py>(cls: &Bound<'py, PyAny>, key: Py<PyAny>) -> PyResult<AsyncStep<'py>> {
    let py = cls.py();
    run_async(py, delete_key(py, key)?)
}

// SDK serde otherwise relies on attrs metadata to reconstruct the record.
#[pyfunction]
fn deserialize_record<'py>(
    cls: &Bound<'py, PyType>,
    data: &Bound<'py, PyDict>,
    version: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let version = cls
        .py()
        .import("builtins")?
        .call_method1("int", (version,))?;
    let supported = cls
        .getattr_opt("__version__")?
        .unwrap_or(0_i32.into_pyobject(cls.py()).unwrap().into_any());
    if version.gt(&supported)? {
        return Err(PyTypeError::new_err(format!(
            "serialized version of {} is newer than module version ({version} > {supported})",
            cls.qualname()?
        )));
    }
    cls.call((), Some(data))
}

const FIELD_NAMES: [&str; 3] = ["key", "value", "description"];

#[pyfunction(signature = (instance, key, value=None, description=None))]
fn init(
    instance: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    value: Option<&Bound<'_, PyAny>>,
    description: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    instance.setattr("key", key)?;
    instance.setattr("value", value)?;
    instance.setattr("description", description)
}

#[pyfunction]
fn variable_repr<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let name: String = instance.get_type().getattr("__qualname__")?.extract()?;
    PyString::new(
        instance.py(),
        "{1}(key={0.key!r}, value={0.value!r}, description={0.description!r})",
    )
    .call_method1(
        "format",
        (instance, name.rsplit(">.").next().unwrap_or(&name)),
    )
}

#[pyfunction]
fn equal<'py>(
    instance: &Bound<'py, PyAny>,
    other: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if !instance.get_type().is(other.get_type()) {
        return Ok(instance.py().NotImplemented().into_bound(instance.py()));
    }
    for field in ["key", "value"] {
        let result = instance
            .getattr(field)?
            .rich_compare(other.getattr(field)?, pyo3::basic::CompareOp::Eq)?;
        if !result.is_truthy()? {
            return Ok(result);
        }
    }
    instance
        .getattr("description")?
        .rich_compare(other.getattr("description")?, pyo3::basic::CompareOp::Eq)
}

#[pyfunction]
fn getstate<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let state = PyDict::new(instance.py());
    for field in FIELD_NAMES {
        state.set_item(field, instance.getattr(field)?)?;
    }
    Ok(state)
}

#[pyfunction]
fn setstate(instance: &Bound<'_, PyAny>, state: &Bound<'_, PyAny>) -> PyResult<()> {
    let setattr = instance
        .py()
        .import("builtins")?
        .getattr("object")?
        .getattr("__setattr__")?;
    if let Ok(values) = state.cast::<PyTuple>() {
        for (field, value) in FIELD_NAMES.into_iter().zip(values.iter()) {
            setattr.call1((instance, field, value))?;
        }
    } else {
        for field in FIELD_NAMES {
            if state.contains(field)? {
                setattr.call1((instance, field, state.get_item(field)?))?;
            }
        }
    }
    Ok(())
}

#[pyfunction(signature = (instance, **changes))]
fn replace<'py>(
    instance: &Bound<'py, PyAny>,
    changes: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let state = getstate(instance)?;
    if let Some(changes) = changes {
        state.update(changes.as_mapping())?;
    }
    instance.get_type().call((), Some(&state))
}

fn set_lookup_signature(function: &Bound<'_, PyAny>, method: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = function.py();
    let signature = py
        .import("inspect")?
        .call_method1("signature", (function,))?;
    let defaults = fields(py, &[("default", &notset(py)?)])?;
    let parameters = signature.getattr("parameters")?;
    let default = parameters
        .get_item("default")?
        .call_method("replace", (), Some(&defaults))?;
    let parameters = [
        parameters.get_item("cls")?,
        parameters.get_item("key")?,
        default,
        parameters.get_item("deserialize_json")?,
    ];
    let replacement = PyDict::new(py);
    replacement.set_item("parameters", PyList::new(py, parameters)?)?;
    method.setattr(
        "__signature__",
        signature.call_method("replace", (), Some(&replacement))?,
    )
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__qualname__", "Variable")?;
    namespace.set_item(
        "__doc__",
        "A generic key/value store for arbitrary content or settings.",
    )?;
    let annotations = PyDict::new(py);
    annotations.set_item("key", "str")?;
    annotations.set_item("value", "Any | None")?;
    annotations.set_item("description", "str | None")?;
    namespace.set_item("__annotations__", &annotations)?;
    namespace.set_item("__slots__", ("key", "value", "description", "__weakref__"))?;
    namespace.set_item("__match_args__", PyTuple::new(py, FIELD_NAMES)?)?;
    let partialmethod = py.import("functools")?.getattr("partialmethod")?;
    // Preserve the annotated signature for providers inspecting Variable.
    let init = py
        .import("functools")?
        .call_method1("partial", (wrap_pyfunction!(init, module)?,))?;
    let inspect = py.import("inspect")?;
    let parameter = inspect.getattr("Parameter")?;
    let kind = parameter.getattr("POSITIONAL_OR_KEYWORD")?;
    let parameters = PyList::empty(py);
    parameters.append(parameter.call1(("self", &kind))?)?;
    for (name, annotation) in annotations.iter() {
        let options = PyDict::new(py);
        options.set_item("annotation", annotation)?;
        if !name.eq("key")? {
            options.set_item("default", py.None())?;
        }
        parameters.append(parameter.call((name, &kind), Some(&options))?)?;
    }
    let options = PyDict::new(py);
    options.set_item("return_annotation", py.None())?;
    init.setattr(
        "__signature__",
        inspect.call_method("Signature", (parameters,), Some(&options))?,
    )?;
    namespace.set_item("__init__", partialmethod.call1((init,))?)?;
    for (name, function) in [
        ("__eq__", wrap_pyfunction!(equal, module)?),
        ("__getstate__", wrap_pyfunction!(getstate, module)?),
        ("serialize", wrap_pyfunction!(getstate, module)?),
        ("__setstate__", wrap_pyfunction!(setstate, module)?),
        ("__replace__", wrap_pyfunction!(replace, module)?),
    ] {
        namespace.set_item(name, partialmethod.call1((function,))?)?;
    }
    let recursive_repr = py.import("reprlib")?.call_method0("recursive_repr")?;
    namespace.set_item(
        "__repr__",
        recursive_repr.call1((wrap_pyfunction!(variable_repr, module)?,))?,
    )?;
    let classmethod = py.import("builtins")?.getattr("classmethod")?;
    namespace.set_item(
        "deserialize",
        classmethod.call1((wrap_pyfunction!(deserialize_record, module)?,))?,
    )?;
    let asynchronous = AsyncMethods::new(py, MODULE_PATH, "Variable")?;
    let get = wrap_pyfunction!(get, module)?;
    let get_method = py.import("functools")?.call_method1("partial", (&get,))?;
    get_method.setattr("__name__", "get")?;
    get_method.setattr("__qualname__", "Variable.get")?;
    get_method.setattr("__module__", MODULE_PATH)?;
    get_method.setattr("__wrapped__", &get)?;
    set_lookup_signature(get.as_any(), &get_method)?;
    namespace.set_item("get", classmethod.call1((get_method,))?)?;

    let aget = wrap_pyfunction!(aget, module)?;
    let aget_method = asynchronous.wrap(aget.clone())?;
    set_lookup_signature(aget.as_any(), &aget_method)?;
    namespace.set_item("aget", classmethod.call1((aget_method,))?)?;

    for method in [
        wrap_pyfunction!(set, module)?,
        wrap_pyfunction!(keys, module)?,
        wrap_pyfunction!(delete, module)?,
    ] {
        namespace.set_item(method.getattr("__name__")?, classmethod.call1((method,))?)?;
    }
    for method in [
        wrap_pyfunction!(aset, module)?,
        wrap_pyfunction!(akeys, module)?,
        wrap_pyfunction!(adelete, module)?,
    ] {
        namespace.set_item(
            method.getattr("__name__")?,
            classmethod.call1((asynchronous.wrap(method)?,))?,
        )?;
    }
    let class = py.get_type::<PyType>().call1(("Variable", (), namespace))?;
    module.setattr("Any", py.import("typing")?.getattr("Any")?)?;
    module.setattr("Variable", class)?;
    Ok(())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    MODULE
        .get_or_try_init(py, || {
            py.import("collections.abc")?
                .getattr("Sequence")?
                .call_method1("register", (py.get_type::<VariableKeys>(),))?;
            let module = PyModule::new(py, MODULE_PATH)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            Ok(module.unbind())
        })
        .map(|module| module.bind(py).clone())
}

pub(crate) fn context_get(
    key: Bound<'_, PyAny>,
    deserialize_json: bool,
) -> PyResult<Bound<'_, PyAny>> {
    let py = key.py();
    Ok(run_sync(
        py,
        lookup(py, key.unbind(), LookupDefault(None), deserialize_json)?,
    )?
    .into_bound(py))
}

#[pyfunction]
fn _get_variable(key: Bound<'_, PyAny>, deserialize_json: bool) -> PyResult<Bound<'_, PyAny>> {
    context_get(key, deserialize_json)
}

#[pyfunction]
fn _async_get_variable(key: Bound<'_, PyAny>, deserialize_json: bool) -> PyResult<AsyncStep<'_>> {
    let py = key.py();
    run_async(
        py,
        lookup(py, key.unbind(), LookupDefault(None), deserialize_json)?,
    )
}

#[pyfunction(signature = (key, value, description=None, serialize_json=false))]
fn _set_variable(
    py: Python<'_>,
    key: Py<PyAny>,
    value: Py<PyAny>,
    description: Option<Py<PyAny>>,
    serialize_json: bool,
) -> PyResult<()> {
    run_sync(
        py,
        write(
            py,
            key,
            value,
            description.unwrap_or_else(|| py.None()),
            serialize_json,
        )?,
    )?;
    Ok(())
}

#[pyfunction(signature = (key, value, description=None, serialize_json=false))]
fn _async_set_variable(
    py: Python<'_>,
    key: Py<PyAny>,
    value: Py<PyAny>,
    description: Option<Py<PyAny>>,
    serialize_json: bool,
) -> PyResult<AsyncStep<'_>> {
    run_async(
        py,
        write(
            py,
            key,
            value,
            description.unwrap_or_else(|| py.None()),
            serialize_json,
        )?,
    )
}

#[pyfunction(signature = (prefix=None))]
fn _get_variable_keys(py: Python<'_>, prefix: Option<Py<PyAny>>) -> PyResult<Py<PyAny>> {
    run_sync(py, list_keys(py, prefix.unwrap_or_else(|| py.None()))?)
}

#[pyfunction(signature = (prefix=None))]
fn _async_get_variable_keys(py: Python<'_>, prefix: Option<Py<PyAny>>) -> PyResult<AsyncStep<'_>> {
    run_async(py, list_keys(py, prefix.unwrap_or_else(|| py.None()))?)
}

#[pyfunction]
fn _delete_variable(py: Python<'_>, key: Py<PyAny>) -> PyResult<()> {
    run_sync(py, delete_key(py, key)?)?;
    Ok(())
}

#[pyfunction]
fn _async_delete_variable(py: Python<'_>, key: Py<PyAny>) -> PyResult<AsyncStep<'_>> {
    run_async(py, delete_key(py, key)?)
}

// The stock Variable class can already be held by providers at activation.
pub(crate) fn register_context_lookup(module: &Bound<'_, PyModule>) -> PyResult<()> {
    for method in [
        wrap_pyfunction!(_get_variable, module)?,
        wrap_pyfunction!(_set_variable, module)?,
        wrap_pyfunction!(_get_variable_keys, module)?,
        wrap_pyfunction!(_delete_variable, module)?,
    ] {
        module.add_function(method)?;
    }
    let methods = AsyncMethods::new(
        module.py(),
        crate::compat::python::sdk::execution_time::context::MODULE_PATH,
        "",
    )?;
    for method in [
        wrap_pyfunction!(_async_get_variable, module)?,
        wrap_pyfunction!(_async_set_variable, module)?,
        wrap_pyfunction!(_async_get_variable_keys, module)?,
        wrap_pyfunction!(_async_delete_variable, module)?,
    ] {
        module.add(
            method
                .getattr("__name__")?
                .cast_into::<pyo3::types::PyString>()?,
            methods.wrap(method)?,
        )?;
    }
    Ok(())
}
