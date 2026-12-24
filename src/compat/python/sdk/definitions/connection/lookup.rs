use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyIterator};

use super::{MODULE_PATH, airflow_error};
use crate::compat::python::async_support::{
    AsyncStep, Operation, OperationCall, await_step, continue_with_result, later, run_async,
    run_sync,
};

const CONTEXT: &str = "airflow.sdk.execution_time.context";
const COMMS: &str = "airflow.sdk.execution_time.comms";
const EXCEPTIONS: &str = "airflow.sdk.exceptions";

pub(super) type Step = Operation<Call>;

pub(super) fn preset(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import(CONTEXT)?.getattr("_preset_connections")
}

fn cache(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("airflow.sdk.execution_time.cache")?
        .getattr("SecretCache")
}

pub(super) enum Call {
    Mask(Py<PyAny>),
    Backend { backend: Py<PyAny>, id: Py<PyAny> },
    Uri(Py<PyAny>),
    Supervisor(Py<PyAny>),
}

fn threaded<'py>(method: Bound<'py, PyAny>, id: Option<&Py<PyAny>>) -> PyResult<Bound<'py, PyAny>> {
    // Backends and their connection objects can share thread-local resources.
    static WORKER: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
    let py = method.py();
    let worker = WORKER.get_or_try_init(py, || {
        py.import("concurrent.futures")?
            .call_method1("ThreadPoolExecutor", (1,))
            .map(Bound::unbind)
    })?;
    let context = py.import("contextvars")?.call_method0("copy_context")?;
    let run = context.getattr("run")?;
    let event_loop = py.import("asyncio")?.call_method0("get_running_loop")?;
    let pending = match id {
        Some(id) => event_loop.call_method1("run_in_executor", (worker, run, method, id))?,
        None => event_loop.call_method1("run_in_executor", (worker, run, method))?,
    };
    let context = context.unbind();
    let future = pending.clone().unbind();
    await_step(continue_with_result(pending, move |result, py| {
        // Apply changes in the awaiting task, including on backend errors.
        // After cancellation the worker may still be using its context.
        if !future.bind(py).call_method0("cancelled")?.is_truthy()? {
            let context = context.bind(py);
            for key in context.try_iter()? {
                let key = key?;
                let value = context.get_item(&key)?;
                if !key.call_method1("get", (context,))?.is(&value) {
                    key.call_method1("set", (value,))?;
                }
            }
        }
        Ok((result?.get_item(0)?, None))
    })?)
}

impl OperationCall for Call {
    fn invoke(&self, py: Python<'_>, asynchronous: bool) -> PyResult<Py<PyAny>> {
        let value = match self {
            Self::Mask(value) => {
                let method = if asynchronous {
                    "amask_secret"
                } else {
                    "mask_secret"
                };
                py.import("airflow.sdk.log")?
                    .call_method1(method, (value,))?
            }
            Self::Uri(value) => {
                let value = value.bind(py);
                if asynchronous {
                    match value
                        .getattr_opt("aget_uri")?
                        .filter(|method| !method.is_none())
                    {
                        Some(method) => method.call0()?,
                        None => threaded(value.getattr("get_uri")?, None)?,
                    }
                } else {
                    value.call_method0("get_uri")?
                }
            }
            Self::Backend { backend, id } => {
                let backend = backend.bind(py);
                if asynchronous {
                    match backend
                        .getattr_opt("aget_connection")?
                        .filter(|method| !method.is_none())
                    {
                        Some(method) => {
                            let value = method.call1((id,))?;
                            if py
                                .import("inspect")?
                                .call_method1("isawaitable", (&value,))?
                                .is_truthy()?
                            {
                                value
                            } else {
                                let completed = py
                                    .import("asyncio")?
                                    .call_method0("get_running_loop")?
                                    .call_method0("create_future")?;
                                completed.call_method1("set_result", (value,))?;
                                completed
                            }
                        }
                        None => threaded(backend.getattr("get_connection")?, Some(id))?,
                    }
                } else {
                    let options = PyDict::new(py);
                    options.set_item("conn_id", id)?;
                    backend.call_method("get_connection", (), Some(&options))?
                }
            }
            Self::Supervisor(id) => {
                let options = PyDict::new(py);
                options.set_item("conn_id", id)?;
                let request = py
                    .import(COMMS)?
                    .call_method("GetConnection", (), Some(&options))?;
                let channel = py
                    .import("airflow.sdk.execution_time.task_runner")?
                    .getattr("SUPERVISOR_COMMS")?;
                let method = if asynchronous { "asend" } else { "send" };
                channel.call_method1(method, (request,))?
            }
        };
        Ok(value.unbind())
    }
}

fn mask_connection(
    connection: Py<PyAny>,
    fields: &'static [&'static str],
    py: Python<'_>,
) -> PyResult<Step> {
    let Some((field, remaining)) = fields.split_first() else {
        return Ok(Operation::Done(connection));
    };
    let value = connection.bind(py).getattr(*field)?;
    if !value.is_truthy()? {
        return mask_connection(connection, remaining, py);
    }
    Ok(later(Call::Mask(value.unbind()), move |py, result| {
        result?;
        mask_connection(connection, remaining, py)
    }))
}

struct Lookup {
    id: Py<PyAny>,
}

impl Lookup {
    fn not_found(&self, py: Python<'_>) -> PyResult<PyErr> {
        airflow_error(
            py,
            "AirflowNotFoundException",
            format!("The conn_id `{}` isn't defined", self.id.bind(py).str()?),
        )
    }

    fn start(&self, py: Python<'_>) -> PyResult<Step> {
        let preset = preset(py)?.call_method0("get")?;
        if !preset.is_none() && preset.contains(&self.id)? {
            return mask_connection(
                preset.get_item(&self.id)?.unbind(),
                &["password", "extra"],
                py,
            );
        }
        let cache = cache(py)?;
        match cache.call_method1("get_connection_uri", (&self.id,)) {
            Ok(uri) => {
                let options = PyDict::new(py);
                options.set_item("conn_id", &self.id)?;
                let conn = py.import(MODULE_PATH)?.getattr("Connection")?.call_method(
                    "from_uri",
                    (uri,),
                    Some(&options),
                )?;
                mask_connection(conn.unbind(), &["password", "extra"], py)
            }
            Err(error) if error.matches(py, cache.getattr("NotPresentException")?)? => {
                let backends = py
                    .import("airflow.sdk.execution_time.supervisor")?
                    .call_method0("ensure_secrets_backend_loaded")?
                    .try_iter()?;
                Self {
                    id: self.id.clone_ref(py),
                }
                .next(backends.unbind(), py)
            }
            Err(error) => Err(error),
        }
    }

    fn next(self, backends: Py<PyIterator>, py: Python<'_>) -> PyResult<Step> {
        let Some(backend) = backends.bind(py).clone().next().transpose()? else {
            return Err(self.not_found(py)?);
        };
        let execution_backend = py
            .import("airflow.sdk.execution_time.secrets.execution_api")?
            .getattr("ExecutionAPISecretsBackend")?;
        // The built-in backend shares the supervisor protocol directly.
        // Custom backends, including subclasses, retain their own method dispatch.
        let supervisor = backend.get_type().is(&execution_backend);
        let backend = backend.unbind();
        let call = if supervisor {
            Call::Supervisor(self.id.clone_ref(py))
        } else {
            Call::Backend {
                backend: backend.clone_ref(py),
                id: self.id.clone_ref(py),
            }
        };
        Ok(later(call, move |py, result| {
            let attempt = result.and_then(|value| {
                if supervisor {
                    self.parse_response(value, py)
                } else {
                    Ok(value)
                }
            });
            match attempt.and_then(|value| Ok(value.bind(py).is_truthy()?.then_some(value))) {
                Ok(Some(connection)) => {
                    let id = self.id.clone_ref(py);
                    let step = later(Call::Uri(connection.clone_ref(py)), move |py, uri| {
                        cache(py)?.call_method1("save_connection_uri", (id, uri?))?;
                        mask_connection(connection, &["password", "extra"], py)
                    });
                    Ok(self.with_fallback(step, backends, backend))
                }
                Ok(None) => self.next(backends, py),
                Err(error) if supervisor && can_fall_back(&error, py)? => self.next(backends, py),
                Err(error) => self.on_error(error, backends, backend, py),
            }
        }))
    }

    fn parse_response(&self, value: Py<PyAny>, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let response = value.bind(py);
        if response.is_instance(&py.import(COMMS)?.getattr("ErrorResponse")?)? {
            let denied = py
                .import(EXCEPTIONS)?
                .getattr("ErrorType")?
                .getattr("PERMISSION_DENIED")?;
            if response.getattr("error")?.eq(denied)? {
                return Err(airflow_error(
                    py,
                    "AirflowSecretsBackendAccessDenied",
                    format!(
                        "Access denied for connection {} by Execution API; refusing to fall back to a less-restrictive secrets backend.",
                        self.id.bind(py).repr()?,
                    ),
                )?);
            }
            return Ok(py.None());
        }
        Ok(super::from_result(response)?.unbind())
    }

    fn with_fallback(self, step: Step, backends: Py<PyIterator>, backend: Py<PyAny>) -> Step {
        match step {
            Operation::Done(_) => step,
            Operation::Call(call, resume) => {
                later(call, move |py, result| match resume(py, result) {
                    Ok(step) => Ok(self.with_fallback(step, backends, backend)),
                    Err(error) => self.on_error(error, backends, backend, py),
                })
            }
        }
    }

    fn on_error(
        self,
        error: PyErr,
        backends: Py<PyIterator>,
        backend: Py<PyAny>,
        py: Python<'_>,
    ) -> PyResult<Step> {
        if !can_fall_back(&error, py)? {
            return Err(error);
        }
        let options = PyDict::new(py);
        options.set_item("exc_info", error.value(py))?;
        py.import(CONTEXT)?.getattr("log")?.call_method("debug", (
            "Unable to retrieve connection from secrets backend (%s). Checking subsequent secrets backend.",
            backend.bind(py).get_type().name()?,
        ), Some(&options))?;
        self.next(backends, py)
    }

    fn translate(&self, error: PyErr, py: Python<'_>) -> PyResult<PyErr> {
        let exceptions = py.import(EXCEPTIONS)?;
        if error.matches(py, exceptions.getattr("AirflowRuntimeError")?)?
            && error
                .value(py)
                .getattr("error")?
                .getattr("error")?
                .eq(exceptions
                    .getattr("ErrorType")?
                    .getattr("CONNECTION_NOT_FOUND")?)?
        {
            let translated = self.not_found(py)?;
            translated.set_context(py, Some(error));
            translated.set_cause(py, None);
            return Ok(translated);
        }
        Ok(error)
    }

    fn translate_step(self, step: Step) -> Step {
        match step {
            Operation::Done(_) => step,
            Operation::Call(call, resume) => {
                later(call, move |py, result| match resume(py, result) {
                    Ok(step) => Ok(self.translate_step(step)),
                    Err(error) => Err(self.translate(error, py)?),
                })
            }
        }
    }
}

fn can_fall_back(error: &PyErr, py: Python<'_>) -> PyResult<bool> {
    Ok(error.is_instance_of::<PyException>(py)
        && !error.matches(
            py,
            py.import(EXCEPTIONS)?
                .getattr("AirflowSecretsBackendAccessDenied")?,
        )?)
}

#[pyfunction]
pub(super) fn get(cls: &Bound<'_, PyAny>, conn_id: Py<PyAny>) -> PyResult<Py<PyAny>> {
    _get_connection(cls.py(), conn_id)
}

#[pyfunction]
pub(super) fn async_get<'py>(
    cls: &Bound<'py, PyAny>,
    conn_id: Py<PyAny>,
) -> PyResult<AsyncStep<'py>> {
    _async_get_connection(cls.py(), conn_id)
}

#[pyfunction]
pub(super) fn _get_connection(py: Python<'_>, conn_id: Py<PyAny>) -> PyResult<Py<PyAny>> {
    let lookup = Lookup { id: conn_id };
    lookup
        .start(py)
        .and_then(|step| run_sync(py, step))
        .or_else(|error| Err(lookup.translate(error, py)?))
}

#[pyfunction]
pub(super) fn _async_get_connection(py: Python<'_>, conn_id: Py<PyAny>) -> PyResult<AsyncStep<'_>> {
    let lookup = Lookup { id: conn_id };
    let step = lookup
        .start(py)
        .or_else(|error| Err(lookup.translate(error, py)?))?;
    run_async(py, lookup.translate_step(step))
}
