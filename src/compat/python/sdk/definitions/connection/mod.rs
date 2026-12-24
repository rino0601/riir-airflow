use pyo3::exceptions::{PyImportError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PySet, PyString, PyType};

use crate::compat::python::async_support::{
    AsyncMethods, AsyncStep, Operation, later, run_async, run_sync,
};

mod lookup;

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

fn extra_operation(slf: &Bound<'_, PyAny>) -> PyResult<lookup::Step> {
    let (extra, mask) = decode_extra(slf)?;
    let extra = extra.unbind();
    if mask {
        Ok(later(
            lookup::Call::Mask(extra.clone_ref(slf.py())),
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
    crate::compat::python::async_support::continue_with(
        slf.call_method0("aextra_dejson")?,
        move |args| {
            Ok((
                instance
                    .bind(args.py())
                    .call_method1("_build_uri", (args.get_item(0)?,))?,
                None,
            ))
        },
    )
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

fn unknown_hook(
    slf: &Bound<'_, PyAny>,
    conn_type: &Bound<'_, PyAny>,
    hooks: &Bound<'_, PyAny>,
) -> PyResult<PyErr> {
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
        if alternative != conn_type && !hooks.call_method1("get", (&alternative,))?.is_none() {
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
    let hooks = py
        .import("airflow.sdk.providers_manager_runtime")?
        .call_method0("ProvidersManagerTaskRuntime")?
        .getattr("hooks")?;
    let hook = hooks.call_method1("get", (&conn_type, py.None()))?;
    if hook.is_none() {
        return Err(unknown_hook(slf, &conn_type, &hooks)?);
    }
    let name = hook.getattr("hook_class_name")?;
    let class = match py
        .import("airflow.sdk._shared.module_loading")?
        .call_method1("import_string", (&name,))
    {
        Err(error) if error.is_instance_of::<PyImportError>(py) => {
            logger(py)?.call_method1(
                "error",
                (
                    "Could not import %s when discovering %s %s",
                    name,
                    hook.getattr("hook_name")?,
                    hook.getattr("package_name")?,
                ),
            )?;
            return Err(error);
        }
        result => result?,
    };
    let params = PyDict::new(py);
    let id_key = hook.getattr("connection_id_attribute_name")?;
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
    let preset = lookup::preset(py)?;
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
        wrap_pyfunction!(lookup::get, module)?,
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
        classmethod.call1((asynchronous.wrap(wrap_pyfunction!(lookup::async_get, module)?)?,))?,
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
    module.add_function(wrap_pyfunction!(lookup::_get_connection, module)?)?;
    let methods = AsyncMethods::new(
        module.py(),
        crate::compat::python::sdk::execution_time::context::MODULE_PATH,
        "",
    )?;
    module.add(
        "_async_get_connection",
        methods.wrap(wrap_pyfunction!(lookup::_async_get_connection, module)?)?,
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
