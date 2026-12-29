use crate::compat::async_support::{
    AsyncMethods, AsyncStep, Operation, OperationCall, await_step, continue_with_result, later,
    run_async, run_sync,
};
use pyo3::exceptions::{PyException, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyIterator, PyList, PySet, PyString, PyType};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.connection";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

const FIELDS: &[(&str, &str)] = &[
    ("conn_id", "str"),
    ("conn_type", "str | None"),
    ("description", "str | None"),
    ("host", "str | None"),
    ("schema", "str | None"),
    ("login", "str | None"),
    ("password", "str | None"),
    ("port", "int | None"),
    ("extra", "str | None"),
];

fn airflow_error(py: Python<'_>, kind: &str, message: String) -> PyResult<PyErr> {
    Ok(PyErr::from_value(
        py.import("airflow.sdk.exceptions")?
            .call_method1(kind, (message,))?,
    ))
}

fn logger(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("logging")?
        .call_method1("getLogger", (MODULE_PATH,))
}

#[pyfunction(signature = (slf, *, conn_id, uri=None, **kwargs))]
fn __init__(
    slf: &Bound<'_, PyAny>,
    conn_id: &Bound<'_, PyAny>,
    uri: Option<&Bound<'_, PyAny>>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let py = slf.py();
    let fields = kwargs.map_or_else(|| Ok(PyDict::new(py)), |values| values.copy())?;
    if let Some(uri) = uri {
        if !fields.is_empty() {
            return Err(airflow_error(
                py,
                "AirflowException",
                concat!(
                    "You must create an object using the URI or individual values ",
                    "(conn_type, host, login, password, schema, port or extra). ",
                    "You can't mix these two ways to create this object."
                )
                .into(),
            )?);
        }
        fields.set_item("conn_id", conn_id)?;
        let parsed = slf.call_method("from_uri", (uri,), Some(&fields))?;
        let values = PyDict::new(py);
        for &(name, _) in FIELDS {
            values.set_item(name, parsed.getattr(name)?)?;
        }
        slf.getattr("__dict__")?.call_method1("update", (values,))?;
    } else {
        for key in fields.keys() {
            let name = key.extract::<String>()?;
            if !FIELDS.iter().any(|&(field, _)| field == name) {
                return Err(PyTypeError::new_err(format!(
                    "Connection.__init__() got an unexpected keyword argument {key:?}"
                )));
            }
        }
        fields.set_item("conn_id", conn_id)?;
        for &(name, _) in FIELDS {
            slf.setattr(name, fields.get_item(name)?)?;
        }
    }
    Ok(())
}

#[pyfunction]
fn _normalize_conn_type(conn_type: &str) -> String {
    if conn_type == "postgresql" {
        "postgres".into()
    } else {
        conn_type.replace('-', "_")
    }
}

#[pyfunction]
fn _create_host<'py>(
    protocol: &Bound<'py, PyAny>,
    host: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if host.is_truthy()? && protocol.is_truthy()? {
        return Ok(
            PyString::new(host.py(), &format!("{}://{}", protocol.str()?, host.str()?)).into_any(),
        );
    }
    Ok(host.clone())
}

fn query_dict<'py>(
    url: &Bound<'py, PyModule>,
    query: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = url.py();
    let options = PyDict::new(py);
    options.set_item("keep_blank_values", true)?;
    let pairs = url.call_method("parse_qsl", (query,), Some(&options))?;
    py.get_type::<PyDict>().call1((pairs,))
}

fn unquote<'py>(
    url: &Bound<'py, PyModule>,
    value: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if value.is_truthy()? {
        url.call_method1("unquote", (value,))
    } else {
        Ok(value)
    }
}

#[pyfunction]
fn from_uri<'py>(
    cls: &Bound<'py, PyAny>,
    uri: &str,
    conn_id: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = cls.py();
    let invalid = || {
        airflow_error(
            py,
            "AirflowException",
            format!("Invalid connection string: {uri}."),
        )
    };
    let schemes = uri.matches("://").count();
    if schemes > 2 {
        return Err(invalid()?);
    }
    let nested = schemes == 2;
    let url = py.import("urllib.parse")?;
    let scheme: String = url
        .call_method1("urlsplit", (uri,))?
        .getattr("scheme")?
        .extract()?;
    let conn_type = cls.call_method1("_normalize_conn_type", (&scheme,))?;
    let rest = uri.replace(&format!("{scheme}://"), if nested { "" } else { "//" });
    if nested
        && rest
            .split("://")
            .next()
            .is_some_and(|prefix| prefix.contains(['@', ':']))
    {
        return Err(invalid()?);
    }
    let parts = url.call_method1("urlsplit", (rest,))?;
    let mut host = parts
        .getattr("hostname")?
        .extract::<Option<String>>()?
        .unwrap_or_default();
    host = url.call_method1("unquote", (&host,))?.extract()?;
    if host.contains('/') {
        let netloc: String = parts.getattr("netloc")?.extract()?;
        let host_part = netloc.rsplit('@').next().unwrap_or_default();
        host = url
            .call_method1(
                "unquote",
                (host_part.split(':').next().unwrap_or_default(),),
            )?
            .extract()?;
    }
    let protocol = if nested {
        parts.getattr("scheme")?
    } else {
        py.None().into_bound(py)
    };
    let path: String = parts.getattr("path")?.extract()?;
    let schema = url.call_method1(
        "unquote",
        (path.char_indices().nth(1).map_or("", |(i, _)| &path[i..]),),
    )?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("conn_id", conn_id)?;
    kwargs.set_item("conn_type", conn_type)?;
    kwargs.set_item("host", cls.call_method1("_create_host", (protocol, host))?)?;
    kwargs.set_item("schema", schema)?;
    kwargs.set_item("login", unquote(&url, parts.getattr("username")?)?)?;
    kwargs.set_item("password", unquote(&url, parts.getattr("password")?)?)?;
    kwargs.set_item("port", parts.getattr("port")?)?;
    let query = parts.getattr("query")?;
    if query.is_truthy()? {
        let parsed = query_dict(&url, &query)?.cast_into::<PyDict>()?;
        let extra = match parsed.get_item(cls.getattr("EXTRA_KEY")?)? {
            Some(value) => value,
            None => py.import("json")?.call_method1("dumps", (parsed,))?,
        };
        kwargs.set_item("extra", extra)?;
    }
    cls.call((), Some(&kwargs))
}

#[pyfunction(signature = (cls, value, conn_id=None))]
fn from_json<'py>(
    cls: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
    conn_id: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = cls.py();
    let json = py.import("json")?;
    let kwargs = json.call_method1("loads", (value,))?;
    let none = py.None();
    let extra = kwargs.call_method1("pop", ("extra", &none))?;
    if extra.is_truthy()? {
        let extra = if extra.is_instance_of::<PyString>() {
            extra
        } else {
            json.call_method1("dumps", (extra,))?
        };
        kwargs.set_item("extra", extra)?;
    }
    let conn_type = kwargs.call_method1("pop", ("conn_type", &none))?;
    if conn_type.is_truthy()? {
        kwargs.set_item(
            "conn_type",
            cls.call_method1("_normalize_conn_type", (conn_type,))?,
        )?;
    }
    let port = kwargs.call_method1("pop", ("port", &none))?;
    if port.is_truthy()? {
        let integer = match py.import("builtins")?.call_method1("int", (&port,)) {
            Err(error) if error.is_instance_of::<PyValueError>(py) => {
                let translated = PyValueError::new_err(format!(
                    "Expected integer value for `port`, but got {} instead.",
                    port.repr()?
                ));
                translated.set_context(py, Some(error));
                return Err(translated);
            }
            result => result?,
        };
        kwargs.set_item("port", integer)?;
    }
    let kwargs = kwargs.cast_into::<PyDict>()?;
    if kwargs.contains("conn_id")? {
        return Err(PyTypeError::new_err(format!(
            "{}() got multiple values for keyword argument 'conn_id'",
            cls.getattr("__qualname__")?.str()?
        )));
    }
    kwargs.set_item("conn_id", conn_id.unwrap_or(none.bind(py)))?;
    cls.call((), Some(&kwargs))
}

fn decode_extra<'py>(slf: &Bound<'py, PyAny>) -> PyResult<(Bound<'py, PyAny>, bool)> {
    let py = slf.py();
    let extra = slf.getattr("extra")?;
    if extra.is_truthy()? {
        let json = py.import("json")?;
        match json.call_method1("loads", (extra,)) {
            Ok(value) => return Ok((value, true)),
            Err(error) if error.matches(py, json.getattr("JSONDecodeError")?)? => {
                let options = PyDict::new(py);
                options.set_item("exc_info", error.value(py))?;
                logger(py)?.call_method(
                    "exception",
                    ("Failed to deserialize extra property `extra`, returning empty dictionary",),
                    Some(&options),
                )?;
            }
            Err(error) => return Err(error),
        }
    }
    Ok((PyDict::new(py).into_any(), false))
}

fn extra_operation(slf: &Bound<'_, PyAny>) -> PyResult<Step> {
    let (extra, mask) = decode_extra(slf)?;
    let extra = extra.unbind();
    if mask {
        Ok(later(
            Call::Mask(extra.clone_ref(slf.py())),
            move |_, result| {
                result?;
                Ok(Operation::Done(extra))
            },
        ))
    } else {
        Ok(Operation::Done(extra))
    }
}

#[pyfunction]
fn _build_uri(slf: &Bound<'_, PyAny>, extra_dejson: &Bound<'_, PyAny>) -> PyResult<String> {
    let py = slf.py();
    let url = py.import("urllib.parse")?;
    let quote = |value: &Bound<'_, PyAny>| -> PyResult<String> {
        url.call_method1("quote", (value, ""))?.extract()
    };
    let conn_type = slf.getattr("conn_type")?;
    let mut uri = if conn_type.is_truthy()? {
        let lower: String = conn_type.call_method0("lower")?.extract()?;
        format!("{}://", lower.replace('_', "-"))
    } else {
        "//".into()
    };
    let host = slf.getattr("host")?;
    let mut hostname = host.clone();
    if host.is_truthy()? {
        let raw: String = host.extract()?;
        if let Some((protocol, rest)) = raw.split_once("://")
            && !conn_type.eq(protocol)?
        {
            if !protocol.is_empty() {
                uri.push_str(protocol);
                uri.push_str("://");
            }
            hostname = PyString::new(py, rest).into_any();
        }
    }
    let login = slf.getattr("login")?;
    let password = slf.getattr("password")?;
    let mut authority = String::new();
    if !login.is_none() {
        authority.push_str(&quote(&login)?);
    }
    if !password.is_none() {
        authority.push(':');
        authority.push_str(&quote(&password)?);
    }
    if !authority.is_empty() {
        uri.push_str(&authority);
        uri.push('@');
    }
    let has_host = hostname.is_truthy()?;
    if has_host {
        uri.push_str(&quote(&hostname)?);
    }
    let port = slf.getattr("port")?;
    if port.is_truthy()? {
        if !has_host && authority.is_empty() {
            uri.push('@');
        }
        uri.push(':');
        uri.push_str(port.str()?.to_str()?);
    }
    let schema = slf.getattr("schema")?;
    let has_schema = schema.is_truthy()?;
    if has_schema {
        uri.push('/');
        uri.push_str(&quote(&schema)?);
    }
    let extra = slf.getattr("extra")?;
    if extra.is_truthy()? {
        let urlencode = url.getattr("urlencode")?;
        let query = match urlencode.call1((extra_dejson,)) {
            Ok(query) if query.is_truthy()? && extra_dejson.eq(query_dict(&url, &query)?)? => query,
            Ok(_) => encoded_extra(slf, &extra, &urlencode)?,
            Err(error) if error.is_instance_of::<PyTypeError>(py) => {
                encoded_extra(slf, &extra, &urlencode)?
            }
            Err(error) => return Err(error),
        };
        uri.push_str(if has_schema { "?" } else { "/?" });
        uri.push_str(query.cast::<PyString>()?.to_str()?);
    }
    Ok(uri)
}

fn encoded_extra<'py>(
    slf: &Bound<'py, PyAny>,
    extra: &Bound<'py, PyAny>,
    urlencode: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let fields = PyDict::new(slf.py());
    fields.set_item(slf.getattr("EXTRA_KEY")?, extra)?;
    urlencode.call1((fields,))
}

#[pyfunction]
fn extra_dejson(slf: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    run_sync(slf.py(), extra_operation(slf)?)
}

#[pyfunction]
fn aextra_dejson<'py>(slf: &Bound<'py, PyAny>) -> PyResult<AsyncStep<'py>> {
    run_async(slf.py(), extra_operation(slf)?)
}

#[pyfunction]
fn get_uri<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    slf.call_method1("_build_uri", (slf.getattr("extra_dejson")?,))
}

#[pyfunction]
fn aget_uri<'py>(slf: &Bound<'py, PyAny>) -> PyResult<AsyncStep<'py>> {
    let instance = slf.clone().unbind();
    crate::compat::async_support::continue_with(slf.call_method0("aextra_dejson")?, move |args| {
        Ok((
            instance
                .bind(args.py())
                .call_method1("_build_uri", (args.get_item(0)?,))?,
            None,
        ))
    })
}

#[pyfunction]
fn get_extra_dejson<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let options = PyDict::new(py);
    options.set_item("stacklevel", 1)?;
    py.import("warnings")?.call_method(
        "warn",
        (
            "`get_extra_dejson` is deprecated and will be removed in a future release. ",
            py.get_type::<pyo3::exceptions::PyDeprecationWarning>(),
        ),
        Some(&options),
    )?;
    slf.getattr("extra_dejson")
}

fn prune<'py>(value: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = value.py();
    if let Ok(dict) = value.cast::<PyDict>() {
        let result = PyDict::new(py);
        for (key, value) in dict {
            if !value.is_none() {
                result.set_item(key, prune(value)?)?;
            }
        }
        Ok(result.into_any())
    } else if let Ok(list) = value.cast::<PyList>() {
        let result = PyList::empty(py);
        for value in list {
            if !value.is_none() {
                result.append(prune(value)?)?;
            }
        }
        Ok(result.into_any())
    } else {
        Ok(value)
    }
}

#[pyfunction(signature = (slf, *, prune_empty=false, validate=true))]
fn to_dict<'py>(
    slf: &Bound<'py, PyAny>,
    prune_empty: bool,
    validate: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let py = slf.py();
    let fields = PyDict::new(py);
    for name in [
        "conn_id",
        "conn_type",
        "description",
        "host",
        "login",
        "password",
        "schema",
        "port",
    ] {
        fields.set_item(name, slf.getattr(name)?)?;
    }
    let fields = if prune_empty {
        prune(fields.into_any())?.cast_into::<PyDict>()?
    } else {
        fields
    };
    let extra = slf.getattr("extra_dejson")?;
    if extra.is_truthy()? || !prune_empty {
        fields.set_item("extra", extra)?;
    }
    if validate {
        py.import("json")?.call_method1("dumps", (&fields,))?;
    }
    Ok(fields)
}

#[pyfunction]
fn as_json<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let options = PyDict::new(py);
    options.set_item("prune_empty", true)?;
    options.set_item("validate", false)?;
    let fields = slf.call_method("to_dict", (), Some(&options))?;
    fields.call_method1("pop", ("conn_id", py.None()))?;
    py.import("json")?.call_method1("dumps", (fields,))
}

fn unknown_hook(slf: &Bound<'_, PyAny>, conn_type: &Bound<'_, PyAny>) -> PyResult<PyErr> {
    let message = if conn_type.is_truthy()? {
        let conn_type = conn_type.str()?;
        let conn_type = conn_type.to_str()?;
        let mut message = format!("Unknown hook type \"{conn_type}\"");
        let dashed = conn_type.contains('-');
        let alternative = if dashed {
            conn_type.replace('-', "_")
        } else {
            conn_type.replace('_', "-")
        };
        if alternative != conn_type
            && crate::compat::provider_runtime::hook(slf.py(), &alternative)?.is_some()
        {
            let alternative = PyString::new(slf.py(), &alternative);
            message.push_str(&format!(
                ", but a hook is registered for {}. ",
                alternative.repr()?
            ));
            message.push_str(if dashed {
                "Spell this connection's type with '_' to reach it."
            } else {
                "Reading a connection from a URI or from JSON decodes '-' back to '_', so this connection cannot reach that hook; the provider has to declare its connection-type with '_'."
            });
        }
        message
    } else {
        format!(
            concat!(
                "Connection {} has no connection type, so no hook could be looked up. ",
                "If it was defined as a URI, note that a URI scheme cannot contain '_' ",
                "(RFC 3986) and such a URI parses with no scheme at all: use '-' in ",
                "the URI instead, which is decoded back to '_' on read."
            ),
            slf.getattr("conn_id")?.repr()?
        )
    };
    airflow_error(slf.py(), "AirflowException", message)
}

#[pyfunction(signature = (slf, *, hook_params=None))]
fn get_hook<'py>(
    slf: &Bound<'py, PyAny>,
    hook_params: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let conn_type = slf.getattr("conn_type")?;
    let Some(class) = crate::compat::provider_runtime::hook(
        py,
        conn_type.extract::<Option<&str>>()?.unwrap_or_default(),
    )?
    else {
        return Err(unknown_hook(slf, &conn_type)?);
    };
    let params = PyDict::new(py);
    let id_key = class.getattr("conn_name_attr")?;
    params.set_item(&id_key, slf.getattr("conn_id")?)?;
    if let Some(extra) = hook_params {
        if !extra.hasattr("keys")? {
            return Err(PyTypeError::new_err(format!(
                "argument after ** must be a mapping, not {}",
                extra.get_type().name()?
            )));
        }
        for key in extra.call_method0("keys")?.try_iter()? {
            let key = key?;
            if params.contains(&key)? {
                return Err(PyTypeError::new_err(format!(
                    "{}() got multiple values for keyword argument {}",
                    class.getattr("__qualname__")?.str()?,
                    key.repr()?
                )));
            }
            params.set_item(&key, extra.get_item(&key)?)?;
        }
    }
    class.call((), Some(&params))
}

#[pyfunction]
fn test_connection(slf: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = slf.py();
    let preset = preset(py)?;
    let current = preset.call_method0("get")?;
    let values = PyDict::new(py);
    if current.is_truthy()? {
        values.call_method1("update", (current,))?;
    }
    values.set_item(slf.getattr("conn_id")?, slf)?;
    let token = preset.call_method1("set", (values,))?;
    let result = test_hook(slf);
    preset.call_method1("reset", (token,))?;
    result
}

fn test_hook(slf: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = slf.py();
    let hook = match slf.call_method0("get_hook") {
        Err(error)
            if error.matches(
                py,
                py.import("airflow.sdk.exceptions")?
                    .getattr("AirflowException")?,
            )? =>
        {
            return Ok((false, error.value(py).str()?)
                .into_pyobject(py)?
                .into_any()
                .unbind());
        }
        result => result?,
    };
    if let Some(method) = hook.getattr_opt("test_connection")?
        && method.is_truthy()?
    {
        return match method.call0() {
            Err(error) if error.is_instance_of::<pyo3::exceptions::PyException>(py) => {
                Ok((false, error.value(py).str()?)
                    .into_pyobject(py)?
                    .into_any()
                    .unbind())
            }
            result => result.map(Bound::unbind),
        };
    }
    let message = format!(
        "Hook {} doesn't implement or inherit test_connection method",
        hook.get_type().name()?
    );
    Ok((false, message).into_pyobject(py)?.into_any().unbind())
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__doc__", "A connection to an external data source.")?;
    namespace.set_item("EXTRA_KEY", "__extra__")?;
    let annotations = PyDict::new(py);
    for &(name, annotation) in FIELDS {
        annotations.set_item(name, annotation)?;
    }
    namespace.set_item("__annotations__", annotations)?;
    let builtins = py.import("builtins")?;
    let partialmethod = py.import("functools")?.getattr("partialmethod")?;
    for method in [
        wrap_pyfunction!(__init__, module)?,
        wrap_pyfunction!(_build_uri, module)?,
        wrap_pyfunction!(get_uri, module)?,
        wrap_pyfunction!(get_extra_dejson, module)?,
        wrap_pyfunction!(get_hook, module)?,
        wrap_pyfunction!(test_connection, module)?,
        wrap_pyfunction!(to_dict, module)?,
        wrap_pyfunction!(as_json, module)?,
    ] {
        namespace.set_item(method.getattr("__name__")?, partialmethod.call1((method,))?)?;
    }
    let classmethod = builtins.getattr("classmethod")?;
    for method in [
        wrap_pyfunction!(from_uri, module)?,
        wrap_pyfunction!(from_json, module)?,
        wrap_pyfunction!(get, module)?,
    ] {
        namespace.set_item(method.getattr("__name__")?, classmethod.call1((method,))?)?;
    }
    let asynchronous = AsyncMethods::new(py, MODULE_PATH, "Connection")?;
    for method in [
        wrap_pyfunction!(aextra_dejson, module)?,
        wrap_pyfunction!(aget_uri, module)?,
    ] {
        namespace.set_item(method.getattr("__name__")?, asynchronous.wrap(method)?)?;
    }
    namespace.set_item(
        "async_get",
        classmethod.call1((asynchronous.wrap(wrap_pyfunction!(async_get, module)?)?,))?,
    )?;
    let staticmethod = builtins.getattr("staticmethod")?;
    for method in [
        wrap_pyfunction!(_create_host, module)?,
        wrap_pyfunction!(_normalize_conn_type, module)?,
    ] {
        namespace.set_item(method.getattr("__name__")?, staticmethod.call1((method,))?)?;
    }
    namespace.set_item(
        "extra_dejson",
        builtins.call_method1("property", (wrap_pyfunction!(extra_dejson, module)?,))?,
    )?;
    let class = py
        .get_type::<PyType>()
        .call1(("Connection", (), namespace))?;
    let options = PyDict::new(py);
    options.set_item("init", false)?;
    let connection =
        py.import("dataclasses")?
            .call_method("dataclass", (class,), Some(&options))?;
    module.add("Connection", connection)?;
    Ok(())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    MODULE
        .get_or_try_init(py, || {
            let module = PyModule::new(py, MODULE_PATH)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            Ok(module.unbind())
        })
        .map(|module| module.bind(py).clone())
}

// An SDK class imported before activation still calls these context entry points.
pub(crate) fn register_context_lookup(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(_get_connection, module)?)?;
    let methods = AsyncMethods::new(
        module.py(),
        crate::compat::python::sdk::execution_time::context::MODULE_PATH,
        "",
    )?;
    module.add(
        "_async_get_connection",
        methods.wrap(wrap_pyfunction!(_async_get_connection, module)?)?,
    )
}

pub(crate) fn from_result<'py>(response: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = response.py();
    let options = PyDict::new(py);
    options.set_item("exclude", PySet::new(py, ["type"])?)?;
    options.set_item("by_alias", true)?;
    let fields = response
        .call_method("model_dump", (), Some(&options))?
        .cast_into::<PyDict>()?;
    py.import(MODULE_PATH)?
        .call_method("Connection", (), Some(&fields))
}

const CONTEXT: &str = "airflow.sdk.execution_time.context";
const COMMS: &str = "airflow.sdk.execution_time.comms";
const EXCEPTIONS: &str = "airflow.sdk.exceptions";

type Step = Operation<Call>;

fn preset(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import(CONTEXT)?.getattr("_preset_connections")
}

fn cache(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("airflow.sdk.execution_time.cache")?
        .getattr("SecretCache")
}

enum Call {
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

fn local_result(connection: Py<PyAny>, py: Python<'_>) -> PyResult<Step> {
    // Local masking is synchronous even for async_get, without supervisor IPC.
    Ok(Operation::Done(run_sync(
        py,
        mask_connection(connection, &["password", "extra"], py)?,
    )?))
}

struct Lookup {
    local: Option<Py<super::dag::InlineTaskInstance>>,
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
        if let Some(ti) = &self.local {
            let backends = py
                .import("airflow.sdk.configuration")?
                .call_method1("ensure_secrets_loaded", (PyList::empty(py),))?;
            return Self {
                id: self.id.clone_ref(py),
                local: Some(ti.clone_ref(py)),
            }
            .next(backends.try_iter()?.unbind(), py);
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
                    local: None,
                    id: self.id.clone_ref(py),
                }
                .next(backends.unbind(), py)
            }
            Err(error) => Err(error),
        }
    }

    fn local_connection(
        &self,
        ti: &super::dag::InlineTaskInstance,
        py: Python<'_>,
    ) -> PyResult<Step> {
        let id = self.id.extract::<String>(py)?;
        let class = py.import(MODULE_PATH)?.getattr("Connection")?;
        if !(id.contains("___") && crate::compat::python::configuration::multi_team(py)?) {
            let env = py
                .import("os")?
                .getattr("environ")?
                .call_method1("get", (format!("AIRFLOW_CONN_{}", id.to_uppercase()),))?;
            if let Some(value) = env.extract::<Option<String>>()?.filter(|v| !v.is_empty()) {
                let method = if value.trim_start().starts_with('{') {
                    "from_json"
                } else {
                    "from_uri"
                };
                match class.call_method1(method, (value, &id)) {
                    Ok(conn) => return local_result(conn.unbind(), py),
                    Err(error) if can_fall_back(&error, py)? => {}
                    Err(error) => return Err(error),
                }
            }
        }
        let Some(conn) = ti.0.connection(&id, &super::variable::fernet_keys(py)?)? else {
            return Err(self.not_found(py)?);
        };
        let fields = PyDict::new(py);
        fields.set_item("conn_id", id)?;
        fields.set_item("conn_type", conn.conn_type)?;
        fields.set_item("description", conn.description)?;
        fields.set_item("host", conn.host)?;
        fields.set_item("schema", conn.schema)?;
        fields.set_item("login", conn.login)?;
        fields.set_item("password", conn.password)?;
        fields.set_item("port", conn.port)?;
        fields.set_item("extra", conn.extra)?;
        local_result(class.call((), Some(&fields))?.unbind(), py)
    }

    fn next(self, backends: Py<PyIterator>, py: Python<'_>) -> PyResult<Step> {
        let Some(backend) = backends.bind(py).clone().next().transpose()? else {
            if let Some(ti) = &self.local {
                return self.local_connection(&ti.borrow(py), py);
            }
            return Err(self.not_found(py)?);
        };
        let supervisor = self.local.is_none()
            && backend.get_type().is(&py
                .import("airflow.sdk.execution_time.secrets.execution_api")?
                .getattr("ExecutionAPISecretsBackend")?);
        // The built-in backend shares the supervisor protocol directly.
        // Custom backends, including subclasses, retain their own method dispatch.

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
                Ok(Some(connection)) if self.local.is_some() => local_result(connection, py),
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
        Ok(from_result(response)?.unbind())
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
fn get(cls: &Bound<'_, PyAny>, conn_id: Py<PyAny>) -> PyResult<Py<PyAny>> {
    _get_connection(cls.py(), conn_id)
}

#[pyfunction]
fn async_get<'py>(cls: &Bound<'py, PyAny>, conn_id: Py<PyAny>) -> PyResult<AsyncStep<'py>> {
    _async_get_connection(cls.py(), conn_id)
}

#[pyfunction]
fn _get_connection(py: Python<'_>, conn_id: Py<PyAny>) -> PyResult<Py<PyAny>> {
    let lookup = Lookup {
        id: conn_id,
        local: super::dag::current_instance(py)?,
    };
    lookup
        .start(py)
        .and_then(|step| run_sync(py, step))
        .or_else(|error| Err(lookup.translate(error, py)?))
}

#[pyfunction]
fn _async_get_connection(py: Python<'_>, conn_id: Py<PyAny>) -> PyResult<AsyncStep<'_>> {
    let lookup = Lookup {
        id: conn_id,
        local: super::dag::current_instance(py)?,
    };
    let step = lookup
        .start(py)
        .or_else(|error| Err(lookup.translate(error, py)?))?;
    run_async(py, lookup.translate_step(step))
}
