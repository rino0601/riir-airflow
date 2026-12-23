//! Own one asyncio loop per server. All task and deadline mutations happen on that loop.
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PySet, PyTuple};

use super::{BridgeError, Transport};
use crate::compat::python::api_fastapi;

pub(super) struct Runtime {
    session: Arc<Session>,
    thread: Mutex<Option<JoinHandle<PyResult<()>>>>,
}

struct Session {
    event_loop: Py<PyAny>,
    app: Py<PyAny>,
    state: Py<PyDict>,
    stop: Py<PyAny>,
    requests: Py<PySet>,
}

impl Runtime {
    pub(super) fn start(mount: &'static str) -> PyResult<Option<Self>> {
        if !Python::attach(api_fastapi::installed)? {
            return Ok(None);
        }
        let (ready, started) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("asgi-runtime".into())
            .spawn(move || {
                Python::attach(|py| {
                    let runner = py.import("asyncio")?.call_method0("Runner")?;
                    let result = serve(&runner, mount, ready);
                    let closed = runner.call_method0("close");
                    result.and(closed.map(drop))
                })
            })?;
        match started.recv() {
            Ok(session) => Ok(Some(Self {
                session,
                thread: Mutex::new(Some(thread)),
            })),
            Err(_) => {
                join(thread)?;
                Err(PyRuntimeError::new_err("ASGI loop exited before startup"))
            }
        }
    }

    pub(super) fn close(&self) -> PyResult<()> {
        if let Some(thread) = self.thread.lock().unwrap().take() {
            Python::attach(|py| {
                let stop = self.session.stop.bind(py);
                self.session
                    .event_loop
                    .bind(py)
                    .call_method1(
                        "call_soon_threadsafe",
                        (stop.getattr("set_result")?, py.None()),
                    )
                    .map(drop)
            })?;
            join(thread)?;
        }
        Ok(())
    }

    pub(super) fn submit(
        &self,
        scope: Bound<'_, PyDict>,
        transport: Py<Transport>,
        timeout: f64,
    ) -> PyResult<Cancellation> {
        let py = scope.py();
        let request = Bound::new(
            py,
            Request {
                session: self.session.clone(),
                transport,
                task: None,
                timer: None,
                expired: false,
            },
        )?;
        self.session.event_loop.bind(py).call_method1(
            "call_soon_threadsafe",
            (request.getattr("start")?, scope, timeout),
        )?;
        Ok(Cancellation {
            event_loop: self.session.event_loop.clone_ref(py),
            cancel: request.getattr("cancel")?.unbind(),
        })
    }
}

fn join(thread: JoinHandle<PyResult<()>>) -> PyResult<()> {
    thread
        .join()
        .map_err(|_| PyRuntimeError::new_err("ASGI loop panicked"))?
}

fn serve(
    runner: &Bound<'_, PyAny>,
    mount: &str,
    ready: mpsc::Sender<Arc<Session>>,
) -> PyResult<()> {
    let py = runner.py();
    let event_loop = runner.call_method0("get_loop")?;
    let factory = wrap_pyfunction!(api_fastapi::create_app, py)?;
    let app = runner.call_method1("run", (factory.call1((mount,))?,))?;
    let state = PyDict::new(py);
    let scope = PyDict::new(py);
    scope.set_item("type", "lifespan")?;
    scope.set_item("asgi", super::asgi_version(py)?)?;
    scope.set_item("state", &state)?;
    let queue = py.import("asyncio")?.call_method0("Queue")?;
    let sender = Bound::new(
        py,
        Lifespan {
            phase: "startup",
            reply: event_loop.call_method0("create_future")?.unbind(),
        },
    )?;
    let coroutine = app.call1((scope, queue.getattr("get")?, &sender))?;
    let task = event_loop.call_method1("create_task", (coroutine,))?;
    let supported = exchange(&event_loop, &queue, &sender, &task, "startup")?;
    if !supported {
        state.clear();
    }
    let session = Arc::new(Session {
        event_loop: event_loop.clone().unbind(),
        app: app.unbind(),
        state: state.unbind(),
        stop: event_loop.call_method0("create_future")?.unbind(),
        requests: PySet::empty(py)?.unbind(),
    });
    ready
        .send(session.clone())
        .map_err(|_| PyRuntimeError::new_err("ASGI server dropped"))?;
    event_loop.call_method1("run_until_complete", (&session.stop,))?;

    let requests = PyTuple::new(py, session.requests.bind(py).iter().collect::<Vec<_>>())?;
    for request in requests.iter() {
        cancel_once(&request)?;
    }
    if !requests.is_empty() {
        let kwargs = PyDict::new(py);
        kwargs.set_item("return_exceptions", true)?;
        let drain = py
            .import("asyncio")?
            .call_method("gather", requests, Some(&kwargs))?;
        event_loop.call_method1("run_until_complete", (drain,))?;
    }
    if supported {
        exchange(&event_loop, &queue, &sender, &task, "shutdown")?;
    }
    // Runner.close cancels and awaits any remaining lifespan or background tasks.
    Ok(())
}

#[pyclass]
struct Lifespan {
    phase: &'static str,
    reply: Py<PyAny>,
}

#[pymethods]
impl Lifespan {
    async fn __call__(slf: Py<Self>, message: Py<PyDict>) -> PyResult<()> {
        Python::attach(|py| {
            let lifespan = slf.borrow(py);
            let reply = lifespan.reply.bind(py);
            let phase = lifespan.phase;
            let event = message
                .bind(py)
                .get_item("type")?
                .and_then(|v| v.extract::<String>().ok())
                .unwrap_or_default();
            let done = reply.call_method0("done")?.is_truthy()?;
            if done
                || (event != format!("lifespan.{phase}.complete")
                    && event != format!("lifespan.{phase}.failed"))
            {
                let error = PyRuntimeError::new_err(format!("Unexpected lifespan event: {event}"));
                if !done {
                    reply.call_method1("set_exception", (error.value(py),))?;
                }
                return Err(error);
            }
            reply.call_method1("set_result", (message,))?;
            Ok(())
        })
    }
}

fn exchange(
    event_loop: &Bound<'_, PyAny>,
    queue: &Bound<'_, PyAny>,
    sender: &Bound<'_, Lifespan>,
    task: &Bound<'_, PyAny>,
    phase: &'static str,
) -> PyResult<bool> {
    let py = event_loop.py();
    let asyncio = py.import("asyncio")?;
    let reply = event_loop.call_method0("create_future")?;
    *sender.borrow_mut() = Lifespan {
        phase,
        reply: reply.clone().unbind(),
    };
    let event = PyDict::new(py);
    event.set_item("type", format!("lifespan.{phase}"))?;
    queue.call_method1("put_nowait", (event,))?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("return_when", asyncio.getattr("FIRST_COMPLETED")?)?;
    let wait = asyncio.call_method("wait", ((&reply, task),), Some(&kwargs))?;
    event_loop.call_method1("run_until_complete", (wait,))?;
    let cancelled = task.call_method0("cancelled")?.is_truthy()?;
    let exited = task.call_method0("done")?.is_truthy()?;
    if exited && !cancelled {
        task.call_method0("exception")?;
    }
    if reply.call_method0("done")?.is_truthy()? {
        let message = reply.call_method0("result")?;
        if message.get_item("type")?.extract::<String>()? == format!("lifespan.{phase}.failed") {
            let detail = message.call_method1("get", ("message", ""))?;
            return Err(PyRuntimeError::new_err(format!(
                "ASGI lifespan {phase} failed: {detail}"
            )));
        }
        if phase == "shutdown" || !exited {
            return Ok(true);
        }
    } else if phase == "startup" && !cancelled {
        // ASGI applications without lifespan may return or raise before replying.
        return Ok(false);
    }
    Err(PyRuntimeError::new_err(format!(
        "ASGI lifespan app exited during {phase}"
    )))
}

fn cancel_once(task: &Bound<'_, PyAny>) -> PyResult<bool> {
    if task.call_method0("done")?.is_truthy()? || task.call_method0("cancelling")?.is_truthy()? {
        return Ok(false);
    }
    task.call_method0("cancel")?.extract()
}

#[pyclass]
struct Request {
    session: Arc<Session>,
    transport: Py<Transport>,
    task: Option<Py<PyAny>>,
    timer: Option<Py<PyAny>>,
    expired: bool,
}

pub(super) struct Cancellation {
    event_loop: Py<PyAny>,
    cancel: Py<PyAny>,
}

impl Cancellation {
    pub(super) fn disconnect(self) -> PyResult<()> {
        Python::attach(|py| {
            self.event_loop
                .call_method1(py, "call_soon_threadsafe", (self.cancel, false))
                .map(drop)
        })
    }
}

#[pymethods]
impl Request {
    fn start(slf: &Bound<'_, Self>, scope: &Bound<'_, PyDict>, timeout: f64) {
        let py = slf.py();
        let mut request = slf.borrow_mut();
        let result = (|| -> PyResult<()> {
            let session = &request.session;
            if session.stop.bind(py).call_method0("done")?.is_truthy()? {
                return Err(PyRuntimeError::new_err("ASGI runtime is closed"));
            }
            scope.set_item("state", session.state.bind(py).copy()?)?;
            let transport = request.transport.bind(py);
            let app = session.app.bind(py).call1((
                scope,
                transport.getattr("receive")?,
                transport.getattr("send")?,
            ))?;
            let event_loop = session.event_loop.bind(py);
            let task = event_loop.call_method1("create_task", (app,))?;
            session.requests.bind(py).add(&task)?;
            task.call_method1("add_done_callback", (slf.getattr("done")?,))?;
            let timer =
                event_loop.call_method1("call_later", (timeout, slf.getattr("cancel")?, true))?;
            request.task = Some(task.unbind());
            request.timer = Some(timer.unbind());
            Ok(())
        })();
        if let Err(error) = result {
            request
                .transport
                .borrow(py)
                .finish(Err(BridgeError::Python(error)));
        }
    }

    fn cancel(&mut self, py: Python<'_>, timeout: bool) -> PyResult<()> {
        if let Some(task) = &self.task {
            if cancel_once(task.bind(py))? {
                self.expired = timeout;
            }
        }
        Ok(())
    }

    fn done(&mut self, task: &Bound<'_, PyAny>) -> PyResult<()> {
        let py = task.py();
        self.task.take();
        if let Some(timer) = self.timer.take() {
            timer.call_method0(py, "cancel")?;
        }
        self.session.requests.bind(py).discard(task)?;
        let transport = self.transport.borrow(py);
        let result = if task.call_method0("cancelled")?.is_truthy()? {
            Err(if self.expired {
                BridgeError::Timeout
            } else {
                BridgeError::Cancelled
            })
        } else {
            task.call_method0("result")
                .map_err(BridgeError::Python)
                .and_then(|_| transport.check_complete())
        };
        transport.finish(result);
        Ok(())
    }
}
