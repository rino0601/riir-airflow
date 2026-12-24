//! Stream Axum HTTP exchanges on the application's asyncio runtime.

mod runtime;
use runtime::Runtime;
use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, StatusCode, Version, header};
use axum::response::{IntoResponse, Response};
use http_body_util::BodyExt;
use percent_encoding::percent_decode_str;
use pyo3::exceptions::{PyOSError, PyValueError};
use pyo3::prelude::*;
use pyo3::pybacked::PyBackedBytes;
use pyo3::types::{PyBool, PyBytes, PyDict, PyInt};
use pyo3_async_runtimes::{TaskLocals, generic};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot, watch};

const FRAME_SIZE: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) struct AsgiBridge {
    runtime: Arc<Runtime>,
    request_limit: usize,
    response_limit: usize,
    timeout: Duration,
}

pub(crate) struct ConnectionInfo {
    pub scheme: String,
    pub root_path: String,
    pub client: Option<SocketAddr>,
    pub server: Option<SocketAddr>,
}

#[derive(Debug)]
pub(crate) enum BridgeError {
    RequestTooLarge,
    RequestBody(axum::Error),
    UnsupportedVersion,
    Timeout,
    Python(PyErr),
    Cancelled,
    CompletionLost,
}

impl fmt::Display for BridgeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RequestBody(error) => write!(formatter, "could not read request body: {error}"),
            Self::Python(error) => write!(formatter, "{error}"),
            _ => write!(formatter, "{self:?}"),
        }
    }
}

impl std::error::Error for BridgeError {}

impl IntoResponse for BridgeError {
    fn into_response(self) -> Response {
        match self {
            Self::RequestTooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "Request body too large"),
            Self::RequestBody(_) => (StatusCode::BAD_REQUEST, "Could not read request body"),
            Self::UnsupportedVersion => (
                StatusCode::HTTP_VERSION_NOT_SUPPORTED,
                "Unsupported HTTP version",
            ),
            Self::Timeout => (StatusCode::GATEWAY_TIMEOUT, "ASGI request timed out"),
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "ASGI request failed"),
        }
        .into_response()
    }
}

impl AsgiBridge {
    pub(crate) fn start(
        mount: &'static str,
        request_limit: usize,
        response_limit: usize,
    ) -> PyResult<Option<Self>> {
        Ok(Runtime::start(mount)?.map(|runtime| Self {
            runtime: Arc::new(runtime),
            request_limit,
            response_limit,
            timeout: REQUEST_TIMEOUT,
        }))
    }

    /// Run alongside Axum's graceful drain after the shutdown signal.
    pub(crate) async fn close(&self) -> Result<(), BridgeError> {
        let runtime = self.runtime.clone();
        tokio::task::spawn_blocking(move || runtime.close())
            .await
            .map_err(|_| BridgeError::CompletionLost)?
            .map_err(BridgeError::Python)
    }

    pub(crate) async fn dispatch(
        &self,
        request: Request<Body>,
        connection: ConnectionInfo,
    ) -> Result<Response, BridgeError> {
        let (parts, body) = request.into_parts();
        let is_head = parts.method == axum::http::Method::HEAD;
        let version = match parts.version {
            Version::HTTP_10 => "1.0",
            Version::HTTP_11 => "1.1",
            Version::HTTP_2 => "2",
            Version::HTTP_3 => "3",
            _ => return Err(BridgeError::UnsupportedVersion),
        };
        if body.size_hint().lower() > self.request_limit as u64 {
            return Err(BridgeError::RequestTooLarge);
        }

        let (head_tx, head_rx) = oneshot::channel();
        let (body_tx, body_rx) = mpsc::channel(1);
        let (end_tx, end_rx) = oneshot::channel();
        let (closed, dropped) = watch::channel(false);
        let (response_complete, _) = watch::channel(false);
        let (done_tx, done_rx) = oneshot::channel();
        let runtime = self.runtime.clone();
        let response_limit = self.response_limit;
        let timeout = self.timeout.as_secs_f64();
        let transport = Transport {
            handle: Handle::current(),
            request: Arc::new(tokio::sync::Mutex::new(Input {
                body,
                remaining: self.request_limit,
                finished: false,
            })),
            response: Arc::new(tokio::sync::Mutex::new(ResponseState::new(
                is_head,
                response_limit,
            ))),
            request_error: Arc::new(Mutex::new(None)),
            output: Arc::new(Mutex::new(Output {
                head: None,
                head_tx: Some(head_tx),
                body_tx: Some(body_tx),
                end_tx: Some(end_tx),
                done_tx: Some(done_tx),
            })),
            dropped: dropped.clone(),
            response_complete,
        };
        let guard = ExchangeGuard(Some(closed));

        // Own submission even if Hyper drops the handler before Python attaches.
        tokio::spawn(async move {
            let submission = tokio::task::spawn_blocking(move || {
                Python::attach(|py| -> PyResult<_> {
                    let scope = scope(py, parts, version, connection)?;
                    let transport = Py::new(py, transport)?;
                    let future = runtime.submit(scope, transport.clone_ref(py), timeout);
                    if let Err(error) = &future {
                        transport
                            .borrow(py)
                            .finish(Err(BridgeError::Python(error.clone_ref(py))));
                    }
                    future
                })
            })
            .await;
            if let Ok(Ok(future)) = submission {
                let mut disconnected = dropped;
                let cancelled = tokio::select! {
                    biased;
                    _ = done_rx => false,
                    result = disconnected.wait_for(|dropped| *dropped) => result.is_ok(),
                };
                if cancelled {
                    let _ = tokio::task::spawn_blocking(move || future.disconnect()).await;
                }
            }
        });

        let head = head_rx.await.map_err(|_| BridgeError::CompletionLost)??;
        let body = if head.suppress_body || head.length == Some(0) {
            guard.finish();
            if is_head && head.length.is_none() {
                // Axum infers Content-Length from the size hint before stripping a HEAD body.
                Body::from_stream(futures_util::stream::empty::<Result<Bytes, BridgeError>>())
            } else {
                Body::empty()
            }
        } else {
            Body::from_stream(futures_util::stream::unfold(
                ResponseStream {
                    body: body_rx,
                    end: Some(end_rx),
                    remaining: head.length,
                    guard,
                },
                ResponseStream::next,
            ))
        };
        let mut response = Response::new(body);
        *response.status_mut() = head.status;
        *response.headers_mut() = head.headers;
        Ok(response)
    }
}

struct ResponseStream {
    body: mpsc::Receiver<Bytes>,
    end: Option<oneshot::Receiver<Result<(), BridgeError>>>,
    remaining: Option<u64>,
    guard: ExchangeGuard,
}

impl ResponseStream {
    async fn next(mut self) -> Option<(Result<Bytes, BridgeError>, Self)> {
        if let Some(bytes) = self.body.recv().await {
            if let Some(remaining) = &mut self.remaining {
                *remaining -= bytes.len() as u64;
                if *remaining == 0 {
                    // Hyper can stop polling as soon as Content-Length is satisfied.
                    self.guard.disarm();
                }
            }
            return Some((Ok(bytes), self));
        }
        match self.end.take()?.await {
            Ok(Ok(())) => {
                self.guard.disarm();
                None
            }
            Ok(Err(error)) => Some((Err(error), self)),
            Err(_) => Some((Err(BridgeError::CompletionLost), self)),
        }
    }
}

struct ExchangeGuard(Option<watch::Sender<bool>>);

impl ExchangeGuard {
    fn disarm(&mut self) {
        self.0.take();
    }

    fn finish(mut self) {
        self.disarm();
    }
}

impl Drop for ExchangeGuard {
    fn drop(&mut self) {
        if let Some(dropped) = &self.0 {
            dropped.send_replace(true);
        }
    }
}

// Run crossover futures on the server's Tokio executor. Each call originates
// on the Python loop, so it can capture the current asyncio context directly.
struct ServerRuntime;

impl generic::Runtime for ServerRuntime {
    type JoinError = tokio::task::JoinError;
    type JoinHandle = tokio::task::JoinHandle<()>;

    fn spawn<F: Future<Output = ()> + Send + 'static>(future: F) -> Self::JoinHandle {
        tokio::spawn(future)
    }

    fn spawn_blocking<F: FnOnce() + Send + 'static>(function: F) -> Self::JoinHandle {
        tokio::task::spawn_blocking(function)
    }
}

impl generic::ContextExt for ServerRuntime {
    fn scope<F, T>(_: TaskLocals, future: F) -> Pin<Box<dyn Future<Output = T> + Send>>
    where
        F: Future<Output = T> + Send + 'static,
    {
        Box::pin(future)
    }

    fn get_task_locals() -> Option<TaskLocals> {
        None
    }
}

struct Input {
    body: Body,
    remaining: usize,
    finished: bool,
}

impl Input {
    async fn next(&mut self) -> Result<(Bytes, bool), BridgeError> {
        if self.finished {
            return std::future::pending().await;
        }
        while let Some(frame) = self.body.frame().await {
            if let Ok(bytes) = frame
                .inspect_err(|_| self.finished = true)
                .map_err(BridgeError::RequestBody)?
                .into_data()
            {
                let Some(remaining) = self.remaining.checked_sub(bytes.len()) else {
                    self.finished = true;
                    return Err(BridgeError::RequestTooLarge);
                };
                self.remaining = remaining;
                self.finished = self.body.is_end_stream();
                return Ok((bytes, !self.finished));
            }
        }
        self.finished = true;
        Ok((Bytes::new(), false))
    }
}

#[pyclass]
struct Transport {
    handle: Handle,
    request: Arc<tokio::sync::Mutex<Input>>,
    response: Arc<tokio::sync::Mutex<ResponseState>>,
    request_error: Arc<Mutex<Option<BridgeError>>>,
    output: Arc<Mutex<Output>>,
    dropped: watch::Receiver<bool>,
    response_complete: watch::Sender<bool>,
}

struct Output {
    head: Option<ResponseHead>,
    head_tx: Option<oneshot::Sender<Result<ResponseHead, BridgeError>>>,
    body_tx: Option<mpsc::Sender<Bytes>>,
    end_tx: Option<oneshot::Sender<Result<(), BridgeError>>>,
    done_tx: Option<oneshot::Sender<()>>,
}

impl Output {
    fn publish_head(&mut self) {
        if let Some(sender) = self.head_tx.take() {
            let result = self.head.take().ok_or(BridgeError::CompletionLost);
            let _ = sender.send(result);
        }
    }

    fn finish_body(&mut self, result: Result<(), BridgeError>) {
        if let Some(sender) = self.end_tx.take() {
            let _ = sender.send(result);
        }
        self.body_tx.take();
    }
}

#[pymethods]
impl Transport {
    // Poll the input from the awaiting coroutine. Delivering the frame and returning
    // the ASGI message happen in one poll, so cancellation cannot discard a frame.
    async fn receive(slf: Py<Self>) -> PyResult<Py<PyDict>> {
        let (request, errors, mut dropped, mut complete) = Python::attach(|py| {
            let transport = slf.borrow(py);
            (
                transport.request.clone(),
                transport.request_error.clone(),
                transport.dropped.clone(),
                transport.response_complete.subscribe(),
            )
        });
        let chunk = tokio::select! {
            biased;
            _ = complete.wait_for(|finished| *finished) => None,
            _ = dropped.wait_for(|dropped| *dropped) => None,
            result = async {
                let mut input = request.lock().await;
                if errors.lock().unwrap().is_some() {return Ok(None);}
                input.next().await.map(Some)
            } => match result {
                Ok(chunk) => chunk,
                Err(error @ BridgeError::RequestBody(_)) => {
                    errors.lock().unwrap().get_or_insert(error);
                    None
                }
                Err(error) => {
                    errors.lock().unwrap().get_or_insert(error);
                    return Err(PyOSError::new_err("Could not read the HTTP request body"));
                }
            },
        };
        Python::attach(|py| {
            let message = PyDict::new(py);
            if let Some((bytes, more)) = chunk {
                message.set_item("type", "http.request")?;
                message.set_item("body", PyBytes::new(py, &bytes))?;
                message.set_item("more_body", more)?;
            } else {
                message.set_item("type", "http.disconnect")?;
            }
            Ok(message.unbind())
        })
    }

    fn send<'py>(&self, py: Python<'py>, message: Py<PyAny>) -> PyResult<Bound<'py, PyAny>> {
        let response = self.response.clone();
        let output = self.output.clone();
        let errors = self.request_error.clone();
        let complete = self.response_complete.clone();
        let _runtime = self.handle.enter();
        generic::future_into_py::<ServerRuntime, _, _>(py, async move {
            let mut state = response.lock().await;
            if let Some(error) = &state.error {
                return Err(Python::attach(|py| error.clone_ref(py)));
            }
            if state.complete {
                return Ok(());
            }
            let result = state.send(message, &output, &errors).await;
            if let Err(error) = &result {
                state.error = Some(Python::attach(|py| error.clone_ref(py)));
            } else if state.complete {
                complete.send_replace(true);
            }
            result
        })
    }
}

struct ResponseState {
    is_head: bool,
    remaining: usize,
    sent: u64,
    metadata_only: bool,
    length: Option<u64>,
    suppress_body: bool,
    forbids_body: bool,
    started: bool,
    complete: bool,
    error: Option<PyErr>,
}

impl ResponseState {
    fn new(is_head: bool, limit: usize) -> Self {
        Self {
            is_head,
            remaining: limit,
            sent: 0,
            metadata_only: false,
            length: None,
            suppress_body: false,
            forbids_body: false,
            started: false,
            complete: false,
            error: None,
        }
    }

    async fn send(
        &mut self,
        message: Py<PyAny>,
        output: &Mutex<Output>,
        errors: &Mutex<Option<BridgeError>>,
    ) -> PyResult<()> {
        let Some((bytes, more)) = Python::attach(|py| self.parse(message.bind(py), output))? else {
            return Ok(());
        };
        if errors.lock().unwrap().is_some() {
            return Err(PyOSError::new_err("Could not read the HTTP request body"));
        }
        let body = if self.suppress_body {
            &[]
        } else {
            bytes.as_ref()
        };
        let sender = {
            let mut output = output.lock().unwrap();
            if !body.is_empty() || !more {
                output.publish_head();
            }
            output.body_tx.clone().ok_or_else(disconnected)?
        };
        for chunk in body.chunks(FRAME_SIZE) {
            let slot = sender.reserve().await.map_err(|_| disconnected())?;
            slot.send(Bytes::copy_from_slice(chunk));
        }
        if !more {
            output.lock().unwrap().finish_body(Ok(()));
            self.complete = true;
        }
        Ok(())
    }

    fn parse(
        &mut self,
        message: &Bound<'_, PyAny>,
        output: &Mutex<Output>,
    ) -> PyResult<Option<(PyBackedBytes, bool)>> {
        let py = message.py();
        let message = message
            .cast::<PyDict>()
            .map_err(|_| PyValueError::new_err("Expected an ASGI HTTP message dictionary"))?;
        let event = message
            .get_item("type")?
            .and_then(|v| v.extract::<String>().ok());
        match (self.started, event.as_deref()) {
            (false, Some("http.response.start")) => {
                let status = message
                    .get_item("status")?
                    .filter(|v| v.is_instance_of::<PyInt>() && !v.is_instance_of::<PyBool>())
                    .and_then(|v| v.extract::<u16>().ok())
                    .filter(|v| (200..=599).contains(v))
                    .ok_or_else(|| PyValueError::new_err("Expected a final HTTP status code"))?;
                if message
                    .get_item("trailers")?
                    .is_some_and(|v| !v.is(&PyBool::new(py, false)))
                {
                    return Err(PyValueError::new_err(
                        "HTTP response trailers are unsupported",
                    ));
                }
                let headers = message
                    .get_item("headers")?
                    .map(|h| parse_headers(&h))
                    .transpose()?
                    .unwrap_or_default();
                let head =
                    response_head(status, headers, self.is_head).map_err(PyValueError::new_err)?;
                self.length = head.length;
                self.forbids_body = head.forbids_body;
                self.suppress_body = head.suppress_body;
                self.metadata_only = self.is_head || status == 304;
                self.started = true;
                output.lock().unwrap().head = Some(head);
                Ok(None)
            }
            (true, Some("http.response.body")) => {
                let body = message
                    .get_item("body")?
                    .unwrap_or_else(|| PyBytes::new(py, b"").into_any());
                let more = message.get_item("more_body")?;
                if !body.is_exact_instance_of::<PyBytes>()
                    || more
                        .as_ref()
                        .is_some_and(|v| !v.is_exact_instance_of::<PyBool>())
                {
                    return Err(PyValueError::new_err(
                        "Expected bytes body and boolean more_body",
                    ));
                }
                let more = more
                    .map(|v| v.extract::<bool>())
                    .transpose()?
                    .unwrap_or(false);
                let body = body.extract::<PyBackedBytes>()?;
                let size = body.as_ref().len();
                self.remaining = self.remaining.checked_sub(size).ok_or_else(|| {
                    PyValueError::new_err("ASGI response body exceeds the configured limit")
                })?;
                self.sent += size as u64;
                if self.forbids_body && size != 0 {
                    return Err(PyValueError::new_err("Response status forbids a body"));
                }
                if let Some(length) = self.length {
                    let metadata_only = self.sent == 0 && self.metadata_only;
                    if self.sent > length || (!more && !metadata_only && self.sent != length) {
                        return Err(PyValueError::new_err("Invalid response Content-Length"));
                    }
                }
                Ok(Some((body, more)))
            }
            _ => Err(PyValueError::new_err("Unexpected ASGI HTTP response event")),
        }
    }
}

type HeaderPair = (PyBackedBytes, PyBackedBytes);

fn parse_headers(headers: &Bound<'_, PyAny>) -> PyResult<Vec<HeaderPair>> {
    let invalid = || PyValueError::new_err("Expected byte pairs for HTTP response headers");
    let mut pairs = Vec::new();
    for pair in headers.try_iter().map_err(|_| invalid())? {
        let pair = pair?;
        let mut items = pair.try_iter().map_err(|_| invalid())?;
        let mut next = || {
            items
                .next()
                .transpose()?
                .filter(|v| v.is_exact_instance_of::<PyBytes>())
                .ok_or_else(invalid)?
                .extract::<PyBackedBytes>()
                .map_err(|_| invalid())
        };
        let name = next()?;
        let value = next()?;
        if items.next().is_some() {
            return Err(invalid());
        }
        if name.as_ref().iter().any(u8::is_ascii_uppercase) {
            return Err(PyValueError::new_err(
                "Expected lowercase HTTP response header names",
            ));
        }
        pairs.push((name, value));
    }
    Ok(pairs)
}

impl Transport {
    fn check_complete(&self) -> Result<(), BridgeError> {
        if let Ok(mut state) = self.response.try_lock() {
            if let Some(error) = state.error.take() {
                return Err(BridgeError::Python(error));
            }
            if state.complete {
                return Ok(());
            }
        }
        Err(BridgeError::Python(PyValueError::new_err(
            "ASGI app returned without a complete HTTP response",
        )))
    }

    fn finish(&self, result: Result<(), BridgeError>) {
        self.response_complete.send_replace(true);
        let mut output = self.output.lock().unwrap();
        if let Some(sender) = output.done_tx.take() {
            let _ = sender.send(());
        }
        let result = self
            .request_error
            .lock()
            .unwrap()
            .take()
            .map_or(result, Err);
        match result {
            Ok(()) => output.finish_body(Ok(())),
            Err(error) => {
                if let Some(sender) = output.head_tx.take() {
                    let _ = sender.send(Err(error));
                    output.finish_body(Ok(()));
                } else {
                    let log = !matches!(error, BridgeError::Cancelled) && !*self.dropped.borrow();
                    if log {
                        eprintln!("ASGI response stream failed: {error:?}");
                    }
                    output.finish_body(Err(error));
                }
            }
        }
    }
}

fn disconnected() -> PyErr {
    PyOSError::new_err("HTTP client disconnected")
}

fn address(value: SocketAddr) -> (String, u16) {
    (value.ip().to_string(), value.port())
}

fn asgi_version(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    let asgi = PyDict::new(py);
    asgi.set_item("version", "3.0")?;
    asgi.set_item("spec_version", "2.0")?;
    Ok(asgi)
}

fn scope<'py>(
    py: Python<'py>,
    parts: Parts,
    version: &str,
    connection: ConnectionInfo,
) -> PyResult<Bound<'py, PyDict>> {
    let asgi = asgi_version(py)?;
    let scope = PyDict::new(py);
    let path = parts.uri.path();
    let headers: Vec<_> = parts
        .headers
        .iter()
        .map(|(name, value)| {
            (
                PyBytes::new(py, name.as_ref()),
                PyBytes::new(py, value.as_bytes()),
            )
        })
        .collect();
    scope.set_item("type", "http")?;
    scope.set_item("asgi", asgi)?;
    scope.set_item("http_version", version)?;
    scope.set_item("method", parts.method.as_str())?;
    scope.set_item("scheme", connection.scheme)?;
    scope.set_item(
        "path",
        percent_decode_str(path).decode_utf8_lossy().as_ref(),
    )?;
    scope.set_item("raw_path", PyBytes::new(py, path.as_bytes()))?;
    scope.set_item(
        "query_string",
        PyBytes::new(py, parts.uri.query().unwrap_or_default().as_bytes()),
    )?;
    scope.set_item("root_path", connection.root_path)?;
    scope.set_item("headers", headers)?;
    scope.set_item("client", connection.client.map(address))?;
    scope.set_item("server", connection.server.map(address))?;
    Ok(scope)
}

struct ResponseHead {
    status: StatusCode,
    headers: HeaderMap,
    length: Option<u64>,
    forbids_body: bool,
    suppress_body: bool,
}

fn response_head(
    status: u16,
    headers: Vec<(PyBackedBytes, PyBackedBytes)>,
    is_head: bool,
) -> Result<ResponseHead, &'static str> {
    let status = StatusCode::from_u16(status).map_err(|_| "Invalid response status")?;
    let mut http_headers = HeaderMap::new();
    // HeaderMap retains each name's values in append order.
    for (name, value) in headers {
        let name =
            HeaderName::from_bytes(name.as_ref()).map_err(|_| "Invalid response header name")?;
        if name == header::TRANSFER_ENCODING {
            continue;
        }
        let value =
            HeaderValue::from_bytes(value.as_ref()).map_err(|_| "Invalid response header value")?;
        http_headers
            .try_append(name, value)
            .map_err(|_| "Too many response headers")?;
    }
    let invalid = "Invalid response Content-Length";
    let mut lengths = http_headers.get_all(header::CONTENT_LENGTH).iter();
    let length = if let Some(value) = lengths.next() {
        let length = value
            .to_str()
            .ok()
            .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or(invalid)?;
        if lengths.next().is_some()
            || status == StatusCode::NO_CONTENT
            || (status == StatusCode::RESET_CONTENT && length != 0)
        {
            return Err(invalid);
        }
        Some(length)
    } else {
        None
    };
    let forbids_body = matches!(
        status,
        StatusCode::NO_CONTENT | StatusCode::RESET_CONTENT | StatusCode::NOT_MODIFIED
    );
    Ok(ResponseHead {
        status,
        headers: http_headers,
        length,
        forbids_body,
        suppress_body: is_head || forbids_body,
    })
}
