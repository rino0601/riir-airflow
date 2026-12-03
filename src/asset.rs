use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyModule, PyString, PyTuple};
use pyo3::{PyTypeInfo, intern};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.asset";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn normalize_noop(parts: Bound<'_, PyAny>) -> Bound<'_, PyAny> {
    parts
}

fn normalizer<'py>(py: Python<'py>, scheme: &str) -> PyResult<Bound<'py, PyAny>> {
    if scheme == "file" {
        return py.import(MODULE_PATH)?.getattr("normalize_noop");
    }
    py.import("airflow.sdk.providers_manager_runtime")?
        .getattr("ProvidersManagerTaskRuntime")?
        .call0()?
        .getattr("asset_uri_handlers")?
        .call_method1("get", (scheme,))
}

#[pyfunction]
fn _sanitize_uri<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = value.py();
    let parse = py.import("urllib.parse")?;
    let uri = value.str()?;
    let parts = parse.call_method1("urlsplit", (&uri,))?;
    let scheme: String = parts.getattr("scheme")?.extract()?;
    if scheme.is_empty() || scheme.starts_with("x-") {
        return Ok(uri.into_any());
    }
    if scheme == "airflow" {
        return Err(PyValueError::new_err("Asset scheme 'airflow' is reserved"));
    }

    let mut netloc = parts.getattr("netloc")?;
    if parts.getattr("password")?.is_truthy()? {
        PyErr::warn(
            py,
            &pyo3::exceptions::PyUserWarning::type_object(py),
            c"An Asset URI should not contain a password. User info has been automatically dropped.",
            3,
        )?;
        netloc = netloc.call_method1("rpartition", ("@",))?.get_item(2)?;
    }

    let query = parts.getattr("query")?;
    let path = parts.getattr("path")?.call_method1("rstrip", ("/",))?;
    let fields = PyDict::new(py);
    fields.set_item("netloc", netloc)?;
    fields.set_item("fragment", "")?;
    fields.set_item(
        "path",
        if path.is_truthy()? {
            path
        } else {
            intern!(py, "/").clone().into_any()
        },
    )?;
    if query.is_truthy()? {
        let pairs = parse.call_method1("parse_qsl", (query,))?;
        pairs.call_method0("sort")?;
        fields.set_item("query", parse.call_method1("urlencode", (pairs,))?)?;
    }
    let parts = parts.call_method("_replace", (), Some(&fields))?;
    let handler = normalizer(py, &scheme)?;
    let parts = if handler.is_none() {
        parts
    } else {
        handler.call1((parts,))?
    };
    parse.call_method1("urlunsplit", (parts,))
}

#[pyfunction]
fn _normalized_uri<'py>(uri: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = uri.py();
    let parse = py.import("urllib.parse")?;
    let parts = parse.call_method1("urlsplit", (uri,))?;
    let scheme: String = parts.getattr("scheme")?.extract()?;
    if scheme.is_empty() {
        return Ok(py.None().into_bound(py));
    }
    let handler = normalizer(py, &scheme)?;
    if handler.is_none() {
        return Ok(py.None().into_bound(py));
    }
    match handler
        .call1((parts,))
        .and_then(|parts| parse.call_method1("urlunsplit", (parts,)))
    {
        Err(error) if error.is_instance_of::<PyValueError>(py) => Ok(py.None().into_bound(py)),
        result => result,
    }
}

fn validate_identifier(
    instance: &Bound<'_, PyAny>,
    attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
    required: bool,
) -> PyResult<()> {
    let problem = if !value.is_instance_of::<PyString>() {
        "must be a string"
    } else if value.len()? > 1500 {
        "cannot exceed 1500 characters"
    } else if value.call_method0("isspace")?.is_truthy()? {
        "cannot be just whitespace"
    } else if required && !value.is_truthy()? {
        "cannot be empty"
    } else if !value.call_method0("isascii")?.is_truthy()?
        && instance
            .py()
            .import(MODULE_PATH)?
            .getattr("SQL_ALCHEMY_CONN")?
            .call_method1("startswith", ("mysql",))?
            .is_truthy()?
    {
        "must only consist of ASCII characters"
    } else {
        return Ok(());
    };
    let class = instance.get_type().name()?;
    let field = attribute.getattr("name")?;
    Err(PyValueError::new_err(format!("{class} {field} {problem}")))
}

#[pyfunction]
fn _identifier(
    instance: &Bound<'_, PyAny>,
    attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    validate_identifier(instance, attribute, value, false)
}

#[pyfunction]
fn _nonempty_identifier(
    instance: &Bound<'_, PyAny>,
    attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    validate_identifier(instance, attribute, value, true)
}

#[pyfunction]
fn _asset_name(
    instance: &Bound<'_, PyAny>,
    attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    validate_identifier(instance, attribute, value, true)?;
    if value.eq("self")? || value.eq("context")? {
        return Err(PyValueError::new_err(format!(
            "prohibited name for asset: {value}"
        )));
    }
    Ok(())
}

#[pyfunction]
fn _watcher_trigger(
    _instance: &Bound<'_, PyAny>,
    _attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let base = value
        .py()
        .import("airflow.triggers.base")?
        .getattr("BaseEventTrigger")?;
    if !value.is_instance(&base)? {
        return Err(PyValueError::new_err(
            "Asset watcher trigger must inherit BaseEventTrigger",
        ));
    }
    Ok(())
}

#[pyfunction]
fn _extra_default(value: Bound<'_, PyAny>) -> Bound<'_, PyAny> {
    if value.is_none() {
        PyDict::new(value.py()).into_any()
    } else {
        value
    }
}

#[pyfunction]
fn _initialize(
    instance: &Bound<'_, PyAny>,
    name: &Bound<'_, PyAny>,
    uri: &Bound<'_, PyAny>,
    options: &Bound<'_, PyDict>,
) -> PyResult<()> {
    let (name, uri) = match (name.is_none(), uri.is_none()) {
        (true, true) => {
            return Err(PyTypeError::new_err(
                "Asset() requires either 'name' or 'uri'",
            ));
        }
        (true, false) => (uri.str()?.into_any(), uri.clone()),
        (false, true) => (name.clone(), name.clone()),
        (false, false) => (name.clone(), uri.clone()),
    };
    let kwargs = PyDict::new(instance.py());
    for (field, value) in options {
        if !value.is_none() {
            kwargs.set_item(field, value)?;
        }
    }
    instance.call_method("__attrs_init__", (name, uri), Some(&kwargs))?;
    Ok(())
}

#[pyfunction]
fn _reference<'py>(
    name: &Bound<'py, PyAny>,
    uri: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let module = name.py().import(MODULE_PATH)?;
    match (name.is_truthy()?, uri.is_truthy()?) {
        (true, true) => Err(PyTypeError::new_err(
            "Asset reference must be made to either name or URI, not both",
        )),
        (false, false) => Err(PyTypeError::new_err(
            "Asset reference expects keyword argument 'name' or 'uri'",
        )),
        (true, false) => module.getattr("AssetNameRef")?.call1((name,)),
        (false, true) => module.getattr("AssetUriRef")?.call1((uri,)),
    }
}

fn asset_fields<'py>(
    asset: &Bound<'py, PyAny>,
    base: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = asset.py();
    let attrs = py.import("attrs")?;
    let fields = attrs.call_method1("fields_dict", (base,))?;
    let filter = attrs
        .getattr("filters")?
        .getattr("include")?
        .call1(PyTuple::new(
            py,
            fields.try_iter()?.collect::<PyResult<Vec<_>>>()?,
        )?)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("filter", filter)?;
    attrs.call_method("asdict", (asset,), Some(&kwargs))
}

#[pyfunction]
fn _asset_eq<'py>(
    instance: &Bound<'py, PyAny>,
    other: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = instance.py();
    let base = py.import(MODULE_PATH)?.getattr("Asset")?;
    if !other.is_instance(&base)? {
        return Ok(py.NotImplemented().into_bound(py));
    }
    Ok(pyo3::types::PyBool::new(
        py,
        asset_fields(instance, &base)?.eq(asset_fields(other, &base)?)?,
    )
    .to_owned()
    .into_any())
}

#[pyfunction]
fn _asset_hash(instance: &Bound<'_, PyAny>) -> PyResult<isize> {
    let py = instance.py();
    let base = py.import(MODULE_PATH)?.getattr("Asset")?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("sort_keys", true)?;
    py.import("json")?
        .call_method("dumps", (asset_fields(instance, &base)?,), Some(&kwargs))?
        .hash()
}

#[pyfunction]
fn _combine<'py>(
    condition: &Bound<'py, PyAny>,
    other: &Bound<'py, PyAny>,
    kind: &str,
    extend: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let py = condition.py();
    let module = py.import(MODULE_PATH)?;
    if !other.is_instance(&module.getattr("BaseAsset")?)? {
        return Ok(py.NotImplemented().into_bound(py));
    }
    let mut objects = if extend {
        condition
            .getattr("objects")?
            .try_iter()?
            .collect::<PyResult<Vec<_>>>()?
    } else {
        vec![condition.clone()]
    };
    objects.push(other.clone());
    module.getattr(kind)?.call1(PyTuple::new(py, objects)?)
}

#[pyfunction]
fn _condition_init(instance: &Bound<'_, PyAny>, objects: &Bound<'_, PyTuple>) -> PyResult<()> {
    let base = instance.py().import(MODULE_PATH)?.getattr("BaseAsset")?;
    for object in objects {
        if !object.is_instance(&base)? {
            return Err(PyTypeError::new_err(
                "expect asset expressions in condition",
            ));
        }
    }
    instance.setattr("objects", objects)
}

#[pyfunction]
fn _requires_batching(objects: &Bound<'_, PyAny>, conjunction: bool) -> PyResult<bool> {
    if conjunction && objects.len()? > 1 {
        return Ok(true);
    }
    for object in objects.try_iter()? {
        if object?.getattr("requires_batching")?.is_truthy()? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[pyfunction]
fn _profile_key(profile: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let name = profile.getattr("name")?;
    let uri = profile.getattr("uri")?;
    let (name, uri) = match (name.is_truthy()?, uri.is_truthy()?) {
        (true, true) => (name, uri),
        (true, false) => (name.clone(), name),
        (false, true) => (uri.clone(), uri),
        (false, false) => return Err(PyValueError::new_err("name and uri cannot both be empty")),
    };
    Ok(profile
        .py()
        .import(MODULE_PATH)?
        .getattr("AssetUniqueKey")?
        .call1((name, uri))?
        .unbind())
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    for function in [
        wrap_pyfunction!(normalize_noop, module)?,
        wrap_pyfunction!(_sanitize_uri, module)?,
        wrap_pyfunction!(_normalized_uri, module)?,
        wrap_pyfunction!(_identifier, module)?,
        wrap_pyfunction!(_nonempty_identifier, module)?,
        wrap_pyfunction!(_asset_name, module)?,
        wrap_pyfunction!(_watcher_trigger, module)?,
        wrap_pyfunction!(_extra_default, module)?,
        wrap_pyfunction!(_initialize, module)?,
        wrap_pyfunction!(_reference, module)?,
        wrap_pyfunction!(_asset_eq, module)?,
        wrap_pyfunction!(_asset_hash, module)?,
        wrap_pyfunction!(_combine, module)?,
        wrap_pyfunction!(_condition_init, module)?,
        wrap_pyfunction!(_requires_batching, module)?,
        wrap_pyfunction!(_profile_key, module)?,
    ] {
        module.add_function(function)?;
    }
    // attrs supplies the Python data model expected by serializers and extensions.
    let source = std::ffi::CString::new(include_str!("asset/declarations.py"))
        .expect("Python class source has no NUL");
    module.py().run(&source, Some(&module.dict()), None)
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
