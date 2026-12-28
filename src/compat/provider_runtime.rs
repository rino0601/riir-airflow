use crate::provider_runtime::{self, HookTarget, Registry};
use pyo3::{
    exceptions::{PyException, PyValueError},
    prelude::*,
    sync::PyOnceLock,
    types::PyDict,
};
use std::{cell::RefCell, collections::HashMap, thread::LocalKey};

thread_local! {
    static DISCOVERING: RefCell<()> = const { RefCell::new(()) };
    static LOADING_ASSETS: RefCell<()> = const { RefCell::new(()) };
    static LOADING_HOOKS: RefCell<()> = const { RefCell::new(()) };
}

// Provider callbacks can import other SDK consumers. Publish only complete
// results and never hold an initialization lock across a Python import.
fn cached<'a, T>(
    py: Python<'_>,
    cache: &'a PyOnceLock<T>,
    loading: &'static LocalKey<RefCell<()>>,
    initialize: impl FnOnce() -> PyResult<T>,
) -> PyResult<Option<&'a T>> {
    if let Some(value) = cache.get(py) {
        return Ok(Some(value));
    }
    loading.with(|state| {
        // A recursive lookup sees no registration yet. Never cache that miss.
        let Ok(_guard) = state.try_borrow_mut() else {
            return Ok(None);
        };
        let value = initialize()?;
        Ok(Some(cache.get_or_init(py, || value)))
    })
}

// Core configuration may run during bootstrap, before DAG code extends
// sys.path. SDK discovery must still see providers at its first lookup.
pub(super) fn core_registry(py: Python<'_>) -> PyResult<Option<&'static Registry>> {
    static CORE: PyOnceLock<Registry> = PyOnceLock::new();
    cached(py, &CORE, &DISCOVERING, || {
        let check = wrap_pyfunction!(super::providers_discovery::incompatibility_reason, py)?;
        discover_registry(py, Some(check.as_any()))
    })
}

fn registry(py: Python<'_>) -> PyResult<Option<&'static Registry>> {
    static REGISTRY: PyOnceLock<Registry> = PyOnceLock::new();
    cached(py, &REGISTRY, &DISCOVERING, || discover_registry(py, None))
}

fn discover_registry(py: Python<'_>, check: Option<&Bound<'_, PyAny>>) -> PyResult<Registry> {
    let validator = provider_runtime::validator().map_err(PyValueError::new_err)?;
    Ok(Registry::new(super::providers_discovery::runtime_metadata(
        py, &validator, check,
    )?))
}

fn load<'py>(py: Python<'py>, path: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import("airflow.sdk._shared.module_loading")?
        .call_method1("import_string", (path,))
}

fn optional<'py>(py: Python<'py>, path: &str) -> PyResult<Option<Bound<'py, PyAny>>> {
    match load(py, path) {
        Ok(value) => Ok(value.is_truthy()?.then_some(value)),
        Err(err) if err.is_instance_of::<PyException>(py) => {
            py.import("logging")?
                .call_method1("getLogger", ("airflow.sdk",))?
                .call_method1("warning", ("Could not import %s: %s", path, err.value(py)))?;
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

pub(super) fn decorator<'py>(py: Python<'py>, name: &str) -> PyResult<Option<Bound<'py, PyAny>>> {
    static CACHE: PyOnceLock<Py<PyDict>> = PyOnceLock::new();
    let cache = CACHE.get_or_init(py, || PyDict::new(py).unbind()).bind(py);
    if let Some(value) = cache.get_item(name)? {
        return Ok(Some(value));
    }
    let Some(path) = registry(py)?.and_then(|r| r.decorators.get(name)) else {
        return Ok(None);
    };
    let value = load(py, path)?;
    cache.set_item(name, &value)?;
    Ok(Some(value))
}

struct Assets {
    handlers: Py<PyDict>,
    factories: Py<PyDict>,
}

fn assets(py: Python<'_>) -> PyResult<Option<&'static Assets>> {
    static ASSETS: PyOnceLock<Assets> = PyOnceLock::new();
    let Some(registry) = registry(py)? else {
        return Ok(None);
    };
    cached(py, &ASSETS, &LOADING_ASSETS, || {
        let assets = registry.assets(|path| optional(py, path))?;
        Ok(Assets {
            handlers: assets.handlers.into_pyobject(py)?.unbind(),
            factories: assets.factories.into_pyobject(py)?.unbind(),
        })
    })
}

pub(super) fn handler<'py>(py: Python<'py>, scheme: &str) -> PyResult<Bound<'py, PyAny>> {
    if let Some(assets) = assets(py)?
        && let Some(value) = assets.handlers.bind(py).get_item(scheme)?
    {
        return Ok(value);
    }
    Ok(py.None().into_bound(py))
}

pub(super) fn factories(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    Ok(match assets(py)? {
        Some(assets) => assets.factories.bind(py).clone(),
        None => PyDict::new(py),
    })
}

fn hook_class<'py>(py: Python<'py>, path: &str) -> PyResult<Option<Bound<'py, PyAny>>> {
    let Some(class) = optional(py, path)? else {
        return Ok(None);
    };
    for attr in ["conn_type", "conn_name_attr", "hook_name"] {
        if !class.hasattr(attr)? || !class.getattr(attr)?.is_truthy()? {
            return Ok(None);
        }
    }
    Ok(Some(class))
}

pub(super) fn hook<'py>(py: Python<'py>, name: &str) -> PyResult<Option<Bound<'py, PyAny>>> {
    static HOOKS: PyOnceLock<HashMap<String, HookTarget>> = PyOnceLock::new();
    let Some(registry) = registry(py)? else {
        return Ok(None);
    };
    let Some(hooks) = cached(py, &HOOKS, &LOADING_HOOKS, || {
        registry.hooks(|path| {
            hook_class(py, path)?
                .map(|class| class.getattr("conn_type")?.extract())
                .transpose()
        })
    })?
    else {
        return Ok(None);
    };
    let path = match hooks.get(name) {
        Some(HookTarget::Class(path)) => path,
        Some(HookTarget::Placeholder) => {
            // Core's display-only hooks have a null class path.
            return py
                .import("airflow.sdk._shared.module_loading")?
                .call_method1("import_string", (py.None(),))
                .map(Some);
        }
        Some(HookTarget::Unavailable) | None => return Ok(None),
    };
    static CACHE: PyOnceLock<Py<PyDict>> = PyOnceLock::new();
    let cache = CACHE.get_or_init(py, || PyDict::new(py).unbind()).bind(py);
    if let Some(class) = cache.get_item(path)? {
        return Ok((!class.is_none()).then_some(class));
    }
    let class = hook_class(py, path)?;
    cache.set_item(path, &class)?;
    Ok(class)
}
