use super::*;
use crate::compat::python::async_support::{
    AsyncMethods, AsyncStep, Operation, OperationCall, later, run_async, run_sync,
};
use pyo3::PyTypeInfo;
use pyo3::exceptions::{PyImportError, PyValueError};
use pyo3::types::PyType;

const CONFIG: &str = "airflow.sdk.configuration";
const STATE: &str = "airflow.sdk._shared.state";
const REF_KEY: &str = "__airflow_state_ref__";

#[pyfunction]
fn _get_worker_state_store_backend(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let kwargs = PyDict::new(py);
    kwargs.set_item("fallback", "")?;
    let name = object(py, CONFIG, "conf")?.call_method(
        "get",
        ("workers", "state_store_backend"),
        Some(&kwargs),
    )?;
    if !name.is_truthy()? {
        return Ok(py.None().into_bound(py));
    }
    let result = object(py, "airflow.sdk._shared.module_loading", "import_string")?
        .call1((&name,))
        .and_then(|class| class.call0());
    match result {
        Err(error)
            if error.is_instance_of::<PyImportError>(py)
                || error.is_instance_of::<PyAttributeError>(py) =>
        {
            let problem = PyValueError::new_err(format!(
                "Could not load worker state backend {}. Check the [workers] state_backend config value. Error: {}",
                name.repr()?,
                error.value(py).str()?
            ));
            problem.set_cause(py, Some(error));
            Err(problem)
        }
        result => result,
    }
}

fn backend(py: Python<'_>) -> PyResult<Option<Bound<'_, PyAny>>> {
    let backend = object(py, MODULE_PATH, "_get_worker_state_store_backend")?.call0()?;
    Ok((!backend.is_none()).then_some(backend))
}

enum Scope {
    Task {
        id: Py<PyAny>,
        scope: Py<PyAny>,
    },
    Asset {
        name: Option<Py<PyAny>>,
        uri: Option<Py<PyAny>>,
        by_name: bool,
    },
}

impl Scope {
    fn label(&self) -> &'static str {
        match self {
            Self::Task { .. } => "Task",
            Self::Asset { .. } => "Asset",
        }
    }

    fn stats(&self) -> &'static str {
        match self {
            Self::Task { .. } => "task_state_store",
            Self::Asset { .. } => "asset_state_store",
        }
    }

    fn reference_api(&self, operation: &str) -> String {
        format!(
            "{operation}_{}_state_store_{}",
            self.label().to_ascii_lowercase(),
            if operation == "serialize" {
                "to_ref"
            } else {
                "from_ref"
            }
        )
    }

    fn identity<'py>(&self, py: Python<'py>) -> (&'static str, Bound<'py, PyAny>) {
        match self {
            Self::Task { id, .. } => ("ti_id", id.bind(py).clone()),
            Self::Asset { name, uri, by_name } => {
                if *by_name {
                    ("name", name.as_ref().expect("named asset").bind(py).clone())
                } else {
                    ("uri", uri.as_ref().expect("asset URI").bind(py).clone())
                }
            }
        }
    }

    fn external<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match self {
            Self::Task { scope, .. } => Ok(scope.bind(py).clone()),
            Self::Asset { name, uri, .. } => {
                let params = PyDict::new(py);
                params.set_item("name", name)?;
                params.set_item("uri", uri)?;
                object(py, STATE, "AssetScope")?.call((), Some(&params))
            }
        }
    }

    fn suffix(&self) -> &'static str {
        match self {
            Self::Task { .. } => "",
            Self::Asset { by_name: true, .. } => "ByName",
            Self::Asset { .. } => "ByUri",
        }
    }
}

enum Call {
    Supervisor(Py<PyAny>),
    Cleanup {
        backend: Py<PyAny>,
        scope: Py<PyAny>,
        key: Option<Py<PyAny>>,
    },
}

impl OperationCall for Call {
    fn invoke(&self, py: Python<'_>, asynchronous: bool) -> PyResult<Py<PyAny>> {
        let result = match self {
            Self::Supervisor(request) => {
                let method = if asynchronous { "asend" } else { "send" };
                supervisor(py)?.call_method1(method, (request,))?
            }
            Self::Cleanup {
                backend,
                scope,
                key,
            } => {
                let backend = backend.bind(py);
                match key {
                    Some(key) => backend.call_method1(
                        if asynchronous { "adelete" } else { "delete" },
                        (scope, key),
                    )?,
                    None => backend
                        .call_method1(if asynchronous { "aclear" } else { "clear" }, (scope,))?,
                }
            }
        };
        Ok(result.unbind())
    }
}

type Step = Operation<Call>;

struct Store {
    scope: Scope,
    stats_tags: Py<PyAny>,
}

impl Store {
    fn new(py: Python<'_>, scope: Scope, stats_tags: Option<Py<PyAny>>) -> PyResult<Self> {
        let stats_tags = match stats_tags {
            Some(tags) if tags.bind(py).is_truthy()? => tags,
            _ => PyDict::new(py).into_any().unbind(),
        };
        Ok(Self { scope, stats_tags })
    }

    fn incr(&self, py: Python<'_>, event: &str) -> PyResult<()> {
        let params = fields(py, [("tags", self.stats_tags.bind(py).clone())])?;
        object(py, "airflow.sdk._shared.observability.metrics", "stats")?.call_method(
            "incr",
            (format!("{}.{event}", self.scope.stats()),),
            Some(&params),
        )?;
        Ok(())
    }

    fn message<'py>(
        &self,
        py: Python<'py>,
        verb: &str,
        key: Option<&Py<PyAny>>,
    ) -> PyResult<(String, Bound<'py, PyDict>)> {
        let params = fields(py, [self.scope.identity(py)])?;
        if let Some(key) = key {
            params.set_item("key", key)?;
        }
        Ok((
            format!(
                "{verb}{}StateStore{}",
                self.scope.label(),
                self.scope.suffix()
            ),
            params,
        ))
    }

    fn get(
        slf: Py<PyAny>,
        store: &Self,
        py: Python<'_>,
        key: Py<PyAny>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Step> {
        let (name, params) = store.message(py, "Get", Some(&key))?;
        Ok(later(
            Call::Supervisor(message(&name, &params)?.unbind()),
            move |py, result| {
                let response = result?.into_bound(py);
                let value = with_store(slf.bind(py), |store| store.read(&response, &key, default))?;
                Ok(Operation::Done(value))
            },
        ))
    }

    fn read(
        &self,
        response: &Bound<'_, PyAny>,
        key: &Py<PyAny>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        let py = response.py();
        if let Some(error) = response_error(response)? {
            let reason = match self.scope {
                Scope::Task { .. } => "TASK_STORE_NOT_FOUND",
                Scope::Asset { .. } => "ASSET_STORE_NOT_FOUND",
            };
            if !missing(&error, py, reason)? {
                return Err(error);
            }
        }
        let found = response.is_instance(&object(
            py,
            COMMS,
            &format!("{}StateStoreResult", self.scope.label()),
        )?)?;
        self.incr(py, if found { "read_found" } else { "read_absent" })?;
        if !found {
            return Ok(default.unwrap_or_else(|| py.None()));
        }
        let stored = response.getattr("value")?;
        if let Some(backend) = backend(py)? {
            if let Ok(marker) = stored.cast::<PyDict>()
                && let Some(reference) = marker.get_item(REF_KEY)?
                && reference.is_truthy()?
            {
                return Ok(backend
                    .call_method1(self.scope.reference_api("deserialize"), (reference,))?
                    .unbind());
            }
            let msg = "was not written through the configured state backend — returning raw stored value. To use the backend, ensure the task that wrote this key had the same backend configured.";
            match &self.scope {
                Scope::Task { .. } => logger(py)?
                    .call_method1("warning", (format!("Task store key %r {msg}"), key))?,
                Scope::Asset { .. } => logger(py)?.call_method1(
                    "warning",
                    (
                        format!("Asset store key %r for asset %r {msg}"),
                        key,
                        self.scope.identity(py).1,
                    ),
                )?,
            };
        }
        Ok(stored.unbind())
    }

    fn set(
        slf: Py<PyAny>,
        store: &Self,
        py: Python<'_>,
        key: Py<PyAny>,
        value: Py<PyAny>,
        retention: Option<Py<PyAny>>,
    ) -> PyResult<Step> {
        if value.bind(py).is_none() {
            return Err(PyValueError::new_err("Cannot set value as None"));
        }
        let (name, params) = store.message(py, "Set", Some(&key))?;
        if matches!(store.scope, Scope::Task { .. }) {
            params.set_item("expires_at", expires_at(py, retention)?)?;
        }
        let stored = if let Some(backend) = backend(py)? {
            let kwargs = fields(
                py,
                [
                    ("value", value.into_bound(py)),
                    ("key", key.bind(py).clone()),
                    ("scope", store.scope.external(py)?),
                ],
            )?;
            let reference =
                backend.call_method(store.scope.reference_api("serialize"), (), Some(&kwargs))?;
            fields(py, [(REF_KEY, reference)])?.into_any()
        } else {
            value.into_bound(py)
        };
        params.set_item("value", &stored)?;
        let request = message(&name, &params)?;
        let limit: isize = object(py, CONFIG, "conf")?
            .call_method1("getint", ("state_store", "max_value_storage_bytes"))?
            .extract()?;
        if limit > 0 {
            let size = object(py, "json", "dumps")?.call1((stored,))?.len()?;
            if size > limit as usize {
                logger(py)?.call_method1("warning", (
                    format!("{} store value for key %r is %d bytes, which exceeds configured max_value_storage_bytes=%d. Consider configuring [workers] state_store_backend to offload large payloads.", store.scope.label()),
                    key, size, limit,
                ))?;
            }
        }
        Ok(later(
            Call::Supervisor(request.unbind()),
            move |py, result| {
                result?;
                with_store(slf.bind(py), |store| store.incr(py, "write"))?;
                Ok(Operation::Done(py.None()))
            },
        ))
    }

    fn cleanup(
        slf: Py<PyAny>,
        store: &Self,
        py: Python<'_>,
        key: Option<Py<PyAny>>,
    ) -> PyResult<Step> {
        let (verb, stat) = if key.is_some() {
            ("Delete", Some("delete"))
        } else if matches!(store.scope, Scope::Task { .. }) {
            ("Clear", Some("clear"))
        } else {
            ("Clear", None)
        };
        let (name, params) = store.message(py, verb, key.as_ref())?;
        Ok(later(
            Call::Supervisor(message(&name, &params)?.unbind()),
            move |py, result| {
                result?;
                with_store(slf.bind(py), |store| {
                    if let Some(stat) = stat {
                        store.incr(py, stat)?;
                    }
                    match backend(py)? {
                        Some(backend) => Ok(later(
                            Call::Cleanup {
                                backend: backend.unbind(),
                                scope: store.scope.external(py)?.unbind(),
                                key,
                            },
                            |py, result| {
                                result?;
                                Ok(Operation::Done(py.None()))
                            },
                        )),
                        None => Ok(Operation::Done(py.None())),
                    }
                })
            },
        ))
    }
}

fn with_store<T>(
    slf: &Bound<'_, PyAny>,
    operation: impl FnOnce(&Store) -> PyResult<T>,
) -> PyResult<T> {
    if let Ok(task) = slf.cast::<TaskStateStoreAccessor>() {
        operation(&task.borrow().0)
    } else {
        operation(&slf.cast::<AssetStateStoreAccessor>()?.borrow().0)
    }
}

fn expires_at(py: Python<'_>, retention: Option<Py<PyAny>>) -> PyResult<Bound<'_, PyAny>> {
    let delta = match retention {
        Some(value) if value.bind(py).is(&object(py, MODULE_PATH, "NEVER_EXPIRE")?) => {
            return Ok(py.None().into_bound(py));
        }
        Some(value) => value.into_bound(py),
        None => {
            let days: i64 = object(py, CONFIG, "conf")?
                .call_method1("getint", ("state_store", "default_retention_days"))?
                .extract()?;
            if days < 0 {
                return Err(PyValueError::new_err(format!(
                    "[state_store] default_retention_days must be >= 0, got {days}. Set to 0 to disable expiry."
                )));
            }
            if days == 0 {
                return Ok(py.None().into_bound(py));
            }
            let params = PyDict::new(py);
            params.set_item("days", days)?;
            object(py, "datetime", "timedelta")?.call((), Some(&params))?
        }
    };
    let now = object(py, "datetime", "datetime")?
        .call_method1("now", (object(py, "datetime", "UTC")?,))?;
    now.call_method1("__add__", (delta,))
}

fn read_step(slf: &Bound<'_, PyAny>, key: Py<PyAny>, default: Option<Py<PyAny>>) -> PyResult<Step> {
    with_store(slf, |store| {
        Store::get(slf.clone().unbind(), store, slf.py(), key, default)
    })
}

fn write_step(
    slf: &Bound<'_, PyAny>,
    key: Py<PyAny>,
    value: Py<PyAny>,
    retention: Option<Py<PyAny>>,
) -> PyResult<Step> {
    with_store(slf, |store| {
        Store::set(slf.clone().unbind(), store, slf.py(), key, value, retention)
    })
}

fn cleanup_step(slf: &Bound<'_, PyAny>, key: Option<Py<PyAny>>) -> PyResult<Step> {
    with_store(slf, |store| {
        Store::cleanup(slf.clone().unbind(), store, slf.py(), key)
    })
}

#[pyfunction(signature = (slf, key, default=None))]
fn aget<'py>(
    slf: &Bound<'py, PyAny>,
    key: Py<PyAny>,
    default: Option<Py<PyAny>>,
) -> PyResult<AsyncStep<'py>> {
    let slf = single_if_group(slf)?;
    run_async(slf.py(), read_step(&slf, key, default)?)
}

#[pyfunction(signature = (slf, key, value, *, retention=None))]
fn aset<'py>(
    slf: &Bound<'py, PyAny>,
    key: Py<PyAny>,
    value: Py<PyAny>,
    retention: Option<Py<PyAny>>,
) -> PyResult<AsyncStep<'py>> {
    run_async(slf.py(), write_step(slf, key, value, retention)?)
}

#[pyfunction(name = "aset")]
fn aset_asset<'py>(
    slf: &Bound<'py, PyAny>,
    key: Py<PyAny>,
    value: Py<PyAny>,
) -> PyResult<AsyncStep<'py>> {
    let slf = single_if_group(slf)?;
    run_async(slf.py(), write_step(&slf, key, value, None)?)
}

#[pyfunction]
fn adelete<'py>(slf: &Bound<'py, PyAny>, key: Py<PyAny>) -> PyResult<AsyncStep<'py>> {
    let slf = single_if_group(slf)?;
    run_async(slf.py(), cleanup_step(&slf, Some(key))?)
}

#[pyfunction]
fn aclear<'py>(slf: &Bound<'py, PyAny>) -> PyResult<AsyncStep<'py>> {
    let slf = single_if_group(slf)?;
    run_async(slf.py(), cleanup_step(&slf, None)?)
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass)]
struct TaskStateStoreAccessor(Store);

#[pymethods]
impl TaskStateStoreAccessor {
    #[new]
    #[pyo3(signature = (ti_id, scope, stats_tags=None))]
    fn new(
        py: Python<'_>,
        ti_id: Py<PyAny>,
        scope: Py<PyAny>,
        stats_tags: Option<Py<PyAny>>,
    ) -> PyResult<Self> {
        Ok(Self(Store::new(
            py,
            Scope::Task { id: ti_id, scope },
            stats_tags,
        )?))
    }

    #[pyo3(signature = (key, default=None))]
    fn get(
        slf: &Bound<'_, Self>,
        key: Py<PyAny>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        run_sync(slf.py(), read_step(slf.as_any(), key, default)?)
    }

    #[pyo3(signature = (key, value, *, retention=None))]
    fn set(
        slf: &Bound<'_, Self>,
        key: Py<PyAny>,
        value: Py<PyAny>,
        retention: Option<Py<PyAny>>,
    ) -> PyResult<()> {
        run_sync(slf.py(), write_step(slf.as_any(), key, value, retention)?)?;
        Ok(())
    }

    fn delete(slf: &Bound<'_, Self>, key: Py<PyAny>) -> PyResult<()> {
        run_sync(slf.py(), cleanup_step(slf.as_any(), Some(key))?)?;
        Ok(())
    }

    fn clear(slf: &Bound<'_, Self>) -> PyResult<()> {
        run_sync(slf.py(), cleanup_step(slf.as_any(), None)?)?;
        Ok(())
    }

    fn _clear_backend_only(&self, py: Python<'_>) -> PyResult<()> {
        if let Some(backend) = backend(py)? {
            backend.call_method1("clear", (self.0.scope.external(py)?,))?;
        }
        Ok(())
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> PyResult<bool> {
        let Ok(other) = other.cast::<Self>() else {
            return Ok(false);
        };
        let py = other.py();
        self.0
            .scope
            .identity(py)
            .1
            .eq(other.borrow().0.scope.identity(py).1)
    }

    fn __hash__(&self, py: Python<'_>) -> PyResult<isize> {
        self.0.scope.identity(py).1.hash()
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        Ok(format!(
            "<TaskStateStoreAccessor ti_id={}>",
            self.0.scope.identity(py).1.str()?
        ))
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass)]
struct AssetStateStoreAccessor(Store);

#[pymethods]
impl AssetStateStoreAccessor {
    #[new]
    #[pyo3(signature = (*, name=None, uri=None, stats_tags=None))]
    fn new(
        py: Python<'_>,
        name: Option<Py<PyAny>>,
        uri: Option<Py<PyAny>>,
        stats_tags: Option<Py<PyAny>>,
    ) -> PyResult<Self> {
        let truthy = |value: &Option<Py<PyAny>>| {
            value
                .as_ref()
                .map_or(Ok(false), |value| value.bind(py).is_truthy())
        };
        let by_name = truthy(&name)?;
        if !by_name && !truthy(&uri)? {
            return Err(PyValueError::new_err(
                "Either `name` or `uri` must be provided",
            ));
        }
        Ok(Self(Store::new(
            py,
            Scope::Asset { name, uri, by_name },
            stats_tags,
        )?))
    }

    #[pyo3(signature = (key, default=None))]
    fn get(
        slf: &Bound<'_, Self>,
        key: Py<PyAny>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        run_sync(slf.py(), read_step(slf.as_any(), key, default)?)
    }

    fn set(slf: &Bound<'_, Self>, key: Py<PyAny>, value: Py<PyAny>) -> PyResult<()> {
        run_sync(slf.py(), write_step(slf.as_any(), key, value, None)?)?;
        Ok(())
    }

    fn delete(slf: &Bound<'_, Self>, key: Py<PyAny>) -> PyResult<()> {
        run_sync(slf.py(), cleanup_step(slf.as_any(), Some(key))?)?;
        Ok(())
    }

    fn clear(slf: &Bound<'_, Self>) -> PyResult<()> {
        run_sync(slf.py(), cleanup_step(slf.as_any(), None)?)?;
        Ok(())
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> PyResult<bool> {
        let Ok(other) = other.cast::<Self>() else {
            return Ok(false);
        };
        let py = other.py();
        self.identity(py)?.eq(other.borrow().identity(py)?)
    }

    fn __hash__(&self, py: Python<'_>) -> PyResult<isize> {
        self.identity(py)?.hash()
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        let (field, value) = self.0.scope.identity(py);
        Ok(format!(
            "<AssetStateStoreAccessor {field}={}>",
            value.repr()?
        ))
    }
}

impl AssetStateStoreAccessor {
    fn identity<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, pyo3::types::PyTuple>> {
        let Scope::Asset { name, uri, .. } = &self.0.scope else {
            unreachable!()
        };
        pyo3::types::PyTuple::new(
            py,
            [
                name.as_ref()
                    .map_or_else(|| py.None(), |name| name.clone_ref(py)),
                uri.as_ref()
                    .map_or_else(|| py.None(), |uri| uri.clone_ref(py)),
            ],
        )
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass, mapping)]
struct AssetStateStoreAccessors {
    by_name: Py<PyDict>,
    by_uri: Py<PyDict>,
}

fn asset_selector<'py>(
    asset: &Bound<'py, PyAny>,
) -> PyResult<Option<(&'static str, Bound<'py, PyAny>)>> {
    let field = if events::is_asset(asset, "Asset")? || events::is_asset(asset, "AssetNameRef")? {
        "name"
    } else if events::is_asset(asset, "AssetUriRef")? {
        "uri"
    } else {
        return Ok(None);
    };
    Ok(Some((field, asset.getattr(field)?)))
}

impl AssetStateStoreAccessors {
    fn single<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let count = self.by_name.bind(py).len() + self.by_uri.bind(py).len();
        if count != 1 {
            return Err(PyValueError::new_err(format!(
                "Task has {count} concrete inlets and outlets — use context['asset_state_store'][MY_ASSET] to specify which"
            )));
        }
        let dict = if self.by_name.bind(py).is_empty() {
            self.by_uri.bind(py)
        } else {
            self.by_name.bind(py)
        };
        Ok(dict.iter().next().expect("one asset accessor").1)
    }
}

fn single_if_group<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    if let Ok(group) = slf.cast::<AssetStateStoreAccessors>() {
        group.borrow().single(slf.py())
    } else {
        Ok(slf.clone())
    }
}

#[pymethods]
impl AssetStateStoreAccessors {
    #[new]
    #[pyo3(signature = (inlets, outlets=None, stats_tags=None))]
    fn new(
        inlets: Bound<'_, PyAny>,
        outlets: Option<Bound<'_, PyAny>>,
        stats_tags: Option<Py<PyAny>>,
    ) -> PyResult<Self> {
        let py = inlets.py();
        let by_name = PyDict::new(py);
        let by_uri = PyDict::new(py);
        let class = object(py, MODULE_PATH, "AssetStateStoreAccessor")?;
        let register = |field: &str, value: Bound<'_, PyAny>, overwrite: bool| -> PyResult<()> {
            let target = if field == "name" { &by_name } else { &by_uri };
            if overwrite || !target.contains(&value)? {
                let params = fields(py, [(field, value.clone())])?;
                params.set_item("stats_tags", &stats_tags)?;
                target.set_item(value, class.call((), Some(&params))?)?;
            }
            Ok(())
        };
        for inlet in inlets.try_iter()? {
            let inlet = inlet?;
            if let Some((field, value)) = asset_selector(&inlet)? {
                register(field, value, true)?;
            } else if events::is_asset(&inlet, "AssetAlias")? {
                let response = request(
                    "GetAssetsByAlias",
                    &fields(py, [("alias_name", inlet.getattr("name")?)])?,
                )?;
                if response.is_instance(&object(py, COMMS, "AssetsByAliasResult")?)? {
                    for asset in response.getattr("assets")?.try_iter()? {
                        register("name", asset?.getattr("name")?, true)?;
                    }
                }
            }
        }
        if let Some(outlets) = outlets {
            for outlet in outlets.try_iter()? {
                if let Some((field, value)) = asset_selector(&outlet?)? {
                    register(field, value, false)?;
                }
            }
        }
        Ok(Self {
            by_name: by_name.unbind(),
            by_uri: by_uri.unbind(),
        })
    }

    fn __getitem__<'py>(&self, key: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        let py = key.py();
        let Some((field, value)) = asset_selector(&key)? else {
            return Err(PyTypeError::new_err(format!(
                "Expected Asset, AssetNameRef, or AssetUriRef; got {}",
                key.get_type().name()?
            )));
        };
        let target = if field == "name" {
            self.by_name.bind(py)
        } else {
            self.by_uri.bind(py)
        };
        target.get_item(value)?.ok_or_else(|| {
            PyKeyError::new_err(format!(
                "{} is not in this task's inlets or outlets",
                key.repr()
                    .map_or_else(|_| "<asset>".to_string(), |value| value.to_string())
            ))
        })
    }

    #[pyo3(signature = (key, default=None))]
    fn get(
        &self,
        py: Python<'_>,
        key: Py<PyAny>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        run_sync(py, read_step(&self.single(py)?, key, default)?)
    }

    fn set(&self, py: Python<'_>, key: Py<PyAny>, value: Py<PyAny>) -> PyResult<()> {
        run_sync(py, write_step(&self.single(py)?, key, value, None)?)?;
        Ok(())
    }

    fn delete(&self, py: Python<'_>, key: Py<PyAny>) -> PyResult<()> {
        run_sync(py, cleanup_step(&self.single(py)?, Some(key))?)?;
        Ok(())
    }

    fn clear(&self, py: Python<'_>) -> PyResult<()> {
        run_sync(py, cleanup_step(&self.single(py)?, None)?)?;
        Ok(())
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        let mut parts = Vec::new();
        for (field, dict) in [("name", &self.by_name), ("uri", &self.by_uri)] {
            for (key, _) in dict.bind(py) {
                parts.push(format!("{field}={}", key.repr()?));
            }
        }
        Ok(format!("<AssetStateStoreAccessors [{}]>", parts.join(", ")))
    }
}

fn add_store<T: PyTypeInfo>(
    module: &Bound<'_, PyModule>,
    name: &'static str,
    task: bool,
) -> PyResult<()> {
    let py = module.py();
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__slots__", ())?;
    let methods = AsyncMethods::new(py, MODULE_PATH, name)?;
    let set = if task {
        wrap_pyfunction!(aset, module)?
    } else {
        wrap_pyfunction!(aset_asset, module)?
    };
    for function in [
        wrap_pyfunction!(aget, module)?,
        set,
        wrap_pyfunction!(adelete, module)?,
        wrap_pyfunction!(aclear, module)?,
    ] {
        namespace.set_item(function.getattr("__name__")?, methods.wrap(function)?)?;
    }
    let class = py
        .get_type::<PyType>()
        .call1((name, (py.get_type::<T>(),), namespace))?;
    module.add(name, class)
}

pub(super) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    add_cached(
        module,
        wrap_pyfunction!(_get_worker_state_store_backend, module)?,
    )?;
    add_store::<TaskStateStoreAccessor>(module, "TaskStateStoreAccessor", true)?;
    add_store::<AssetStateStoreAccessor>(module, "AssetStateStoreAccessor", false)?;
    add_store::<AssetStateStoreAccessors>(module, "AssetStateStoreAccessors", false)
}
