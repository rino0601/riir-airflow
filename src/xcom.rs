use std::sync::OnceLock;

use pyo3::exceptions::{PyRuntimeError, PyStopIteration, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::pyclass::{PyTraverseError, PyVisit};
use pyo3::types::{PyCFunction, PyDict, PyList, PyModule, PyString, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.sdk.bases.xcom";

static XCOM_MODULE: OnceLock<Py<PyModule>> = OnceLock::new();

const MAX_QUOTED_KEY_LENGTH: usize = 200;
const MIN_READABLE_BYTES: usize = 8;
const XCOM_VALUE_WRAPPER: &str = "_XComValueWrapper";

// Defer the Airflow import until the module replacements have been installed.
fn comms_attr<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import("airflow.sdk.execution_time.comms")?.getattr(name)
}

fn module_attr<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    module(py)?.getattr(name)
}

fn default_map_index() -> Py<PyAny> {
    Python::attach(|py| (-1i64).into_pyobject(py).unwrap().into_any().unbind())
}

fn kwargs<'py>(
    py: Python<'py>,
    items: &[(&str, Bound<'py, PyAny>)],
) -> PyResult<Bound<'py, PyDict>> {
    let kwargs = PyDict::new(py);
    for (name, value) in items {
        kwargs.set_item(name, value)?;
    }
    Ok(kwargs)
}

fn value_wrapper<'py>(py: Python<'py>, value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    module_attr(py, XCOM_VALUE_WRAPPER)?.call1((value,))
}

fn log_debug(py: Python<'_>, message: &str, kwargs: &Bound<'_, PyDict>) -> PyResult<()> {
    module_attr(py, "log")?
        .getattr("debug")?
        .call((message,), Some(kwargs))?;
    Ok(())
}

fn is_preferred_over(xcom: &Bound<'_, PyAny>, new_hook: &str, old_hook: &str) -> PyResult<bool> {
    let mro = xcom.getattr("__mro__")?;
    // The closest override wins, including legacy hooks on subclasses of new backends.
    let mut new_index = None;
    let mut old_index = None;
    for (index, class) in mro.try_iter()?.enumerate() {
        let class = class?;
        let namespace = class.getattr("__dict__")?;
        if new_index.is_none() && namespace.contains(new_hook)? {
            new_index.get_or_insert(index);
        }
        if old_index.is_none() && namespace.contains(old_hook)? {
            old_index.get_or_insert(index);
        }
        if let (Some(new_index), Some(old_index)) = (new_index, old_index) {
            return Ok(new_index <= old_index);
        }
    }
    Err(PyStopIteration::new_err(()))
}

fn public_map_index(ti: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let map_index = ti.getattr("map_index")?;
    if map_index.is_none() {
        Ok((-1i64).into_pyobject(ti.py()).unwrap().into_any().unbind())
    } else {
        Ok(map_index.unbind())
    }
}

fn own_coordinate<'py>(py: Python<'py>, ti: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let region_id = ti.getattr("region_id")?;
    let uuid = py.import("uuid")?;
    let nil = uuid.getattr("UUID")?.call(
        (),
        Some(&kwargs(py, &[("int", 0i64.into_pyobject(py)?.into_any())])?),
    )?;
    let in_region = if region_id.is_none() {
        false
    } else {
        !region_id.eq(&nil)?
    };
    let coordinate = module_attr(py, "XComCoordinate")?;
    let region = if in_region {
        region_id
    } else {
        py.None().into_bound(py)
    };
    let region_index = if in_region {
        ti.getattr("region_index")?
    } else {
        py.None().into_bound(py)
    };
    coordinate.call1((
        ti.getattr("dag_id")?,
        ti.getattr("run_id")?,
        ti.getattr("task_id")?,
        ti.getattr("id")?,
        region,
        region_index,
    ))
}

#[pyfunction(name = "_build_object_name")]
fn build_object_name(py: Python<'_>, key: &str) -> PyResult<String> {
    let mut quoted = String::with_capacity(key.len());
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in key.as_bytes() {
        let safe = matches!(
            byte,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~'
        );
        if safe {
            quoted.push(*byte as char);
        } else {
            quoted.push('%');
            quoted.push(HEX[(byte >> 4) as usize] as char);
            quoted.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    if quoted.trim_matches('.').is_empty() {
        quoted = quoted.replace('.', "%2E");
    }
    if quoted.len() <= MAX_QUOTED_KEY_LENGTH {
        return Ok(quoted);
    }
    Ok(py
        .import("hashlib")?
        .getattr("sha256")?
        .call1((pyo3::types::PyBytes::new(py, key.as_bytes()),))?
        .call_method0("hexdigest")?
        .extract()?)
}

fn decode_ignore(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(value) => value.to_owned(),
        Err(error) => String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned(),
    }
}

/// Build a byte-limited storage path for the given XCom key.
#[pyfunction(name = "build_path")]
#[pyo3(signature = (slf, /, prefix, key, *, suffix = "", max_length = 1024), text_signature = "(self, prefix, key, *, suffix='', max_length=1024)")]
fn coordinate_build_path(
    slf: &Bound<'_, PyAny>,
    prefix: &str,
    key: &str,
    suffix: &str,
    max_length: i64,
) -> PyResult<String> {
    let py = slf.py();
    let ti_id = slf.getattr("ti_id")?;
    let instance = if ti_id.is_none() {
        format!("write-{}", module_attr(py, "uuid4")?.call0()?)
    } else {
        format!("ti-{}", ti_id.str()?)
    };
    let name = format!("{}{}", build_object_name(py, key)?, suffix);
    let mut readable = vec![
        slf.getattr("dag_id")?.extract::<String>()?,
        slf.getattr("run_id")?.extract::<String>()?,
        slf.getattr("task_id")?.extract::<String>()?,
    ];
    let head = prefix.strip_suffix('/').unwrap_or(prefix);

    let join = |readable: &[String]| {
        let mut parts = Vec::with_capacity(readable.len() + 3);
        if !head.is_empty() {
            parts.push(head.to_owned());
        }
        for part in readable {
            if !part.is_empty() {
                parts.push(part.clone());
            }
        }
        if !instance.is_empty() {
            parts.push(instance.clone());
        }
        if !name.is_empty() {
            parts.push(name.clone());
        }
        parts.join("/")
    };

    let mut path = join(&readable);
    while path.len() > max_length.max(0) as usize {
        let longest = readable
            .iter()
            .enumerate()
            .max_by_key(|(index, value)| (value.len(), std::cmp::Reverse(*index)))
            .map(|(index, _)| index)
            .unwrap_or(0);
        let encoded = readable[longest].as_bytes();
        if encoded.len() <= MIN_READABLE_BYTES {
            let key_repr = PyString::new(py, key).repr()?.to_string();
            let prefix_repr = PyString::new(py, prefix).repr()?.to_string();
            return Err(PyValueError::new_err(format!(
                "Cannot fit an XCom path for key {key_repr} in {max_length} bytes under {prefix_repr}"
            )));
        }
        readable[longest] = decode_ignore(&encoded[..encoded.len() - 1]);
        path = join(&readable);
    }
    Ok(path)
}

#[pyfunction(name = "_is_preferred_over")]
fn is_preferred_over_py(xcom: &Bound<'_, PyAny>, new_hook: &str, old_hook: &str) -> PyResult<bool> {
    is_preferred_over(xcom, new_hook, old_hook)
}

#[pyfunction(name = "_is_legacy_xcom_backend")]
fn is_legacy_xcom_backend(py: Python<'_>, xcom: &Bound<'_, PyAny>) -> PyResult<bool> {
    let preferred = module_attr(py, "_is_preferred_over")?
        .call1((xcom, "store_value", "serialize_value"))?
        .extract::<bool>()?;
    Ok(!preferred)
}

#[pyfunction(name = "_public_map_index")]
fn public_map_index_py(ti: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    public_map_index(ti)
}

#[pyfunction(name = "_own_coordinate")]
fn own_coordinate_py(py: Python<'_>, ti: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    Ok(own_coordinate(py, ti)?.unbind())
}

#[pyfunction(name = "_find_own_coordinate")]
#[pyo3(signature = (dag_id, run_id, task_id, map_index))]
fn find_own_coordinate(
    py: Python<'_>,
    dag_id: &str,
    run_id: &str,
    task_id: &str,
    map_index: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    // DAG definitions import XCom. Resolve task context only when performing a write.
    let context_module = py.import("airflow.sdk.definitions._internal.contextmanager")?;
    let current_context = context_module.getattr("_CURRENT_CONTEXT")?;
    let owner = if let Some(trigger_ti) = module_attr(py, "_current_trigger_ti")?
        .call_method0("get")?
        .extract::<Option<Py<PyAny>>>()?
    {
        trigger_ti.bind(py).clone()
    } else if current_context.is_truthy()? {
        let last = current_context.get_item(-1)?;
        match last.call_method1("get", ("ti",))? {
            running if !running.is_none() => running,
            _ => return Ok(py.None()),
        }
    } else {
        return Ok(py.None());
    };

    let owner_public = module_attr(py, "_public_map_index")?.call1((&owner,))?;
    let owner_key = PyTuple::new(
        py,
        [
            owner.getattr("dag_id")?,
            owner.getattr("run_id")?,
            owner.getattr("task_id")?,
            owner_public,
        ],
    )?;
    let requested = PyTuple::new(
        py,
        [
            PyString::new(py, dag_id).into_any(),
            PyString::new(py, run_id).into_any(),
            PyString::new(py, task_id).into_any(),
            map_index.clone(),
        ],
    )?;
    if owner_key.eq(&requested)? {
        Ok(module_attr(py, "_own_coordinate")?
            .call1((owner,))?
            .unbind())
    } else {
        Ok(py.None())
    }
}

fn send_comms_message(py: Python<'_>, msg: &Bound<'_, PyAny>) -> PyResult<()> {
    supervisor_comms(py)?.call_method1("send", (msg,))?;
    Ok(())
}

// The Python coroutine awaits each step in the caller's task. Rust selects
// the operation and its continuation, while asyncio handles cancellation and context.
type AsyncStep<'py> = (Bound<'py, PyAny>, Option<Bound<'py, PyCFunction>>);

fn continue_with<'py>(
    pending: Bound<'py, PyAny>,
    resume: impl for<'a> Fn(&Bound<'a, PyTuple>) -> PyResult<AsyncStep<'a>> + Send + Sync + 'static,
) -> PyResult<AsyncStep<'py>> {
    let continuation = PyCFunction::new_closure(pending.py(), None, None, move |args, _| {
        let (value, next) = resume(args)?;
        PyResult::Ok((value.unbind(), next.map(Bound::unbind)))
    })?;
    Ok((pending, Some(continuation)))
}

fn discard_result<'py>(args: &Bound<'py, PyTuple>) -> PyResult<AsyncStep<'py>> {
    Ok((args.py().None().into_bound(args.py()), None))
}

fn supervisor_comms(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("airflow.sdk.execution_time.task_runner")?
        .getattr("SUPERVISOR_COMMS")
}

fn to_thread<'py>(
    callable: Bound<'py, PyAny>,
    args: impl IntoIterator<Item = Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = callable.py();
    module_attr(py, "asyncio")?
        .getattr("to_thread")?
        .call1(PyTuple::new(
            py,
            std::iter::once(callable).chain(args).collect::<Vec<_>>(),
        )?)
}

fn set_options<'py>(
    py: Python<'py>,
    dag_result: bool,
    mapped_length: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyDict>> {
    let options = PyDict::new(py);
    options.set_item("dag_result", dag_result)?;
    options.set_item(
        "mapped_length",
        mapped_length.map_or_else(|| py.None().into_bound(py), Clone::clone),
    )?;
    Ok(options)
}

fn write_coordinate<'py>(
    py: Python<'py>,
    dag_id: &str,
    run_id: &str,
    task_id: &str,
    map_index: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let own =
        module_attr(py, "_find_own_coordinate")?.call1((dag_id, run_id, task_id, map_index))?;
    if own.is_none() {
        module_attr(py, "XComCoordinate")?.call1((dag_id, run_id, task_id))
    } else {
        Ok(own)
    }
}

fn async_send_step<'py>(
    pending: Bound<'py, PyAny>,
    cls: &Bound<'py, PyAny>,
) -> PyResult<AsyncStep<'py>> {
    let cls = cls.clone().unbind();
    continue_with(pending, move |args| {
        let send = cls
            .bind(args.py())
            .call_method1("_asend_set", (args.get_item(0)?,))?;
        continue_with(send, discard_result)
    })
}

#[pyfunction(name = "set")]
#[pyo3(signature = (cls, key, value, *, dag_id, task_id, run_id, map_index = default_map_index(), dag_result = false), text_signature = "(cls, key, value, *, dag_id, task_id, run_id, map_index=-1, dag_result=False)")]
fn base_xcom_set(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
    dag_id: &str,
    task_id: &str,
    run_id: &str,
    map_index: Py<PyAny>,
    dag_result: bool,
) -> PyResult<()> {
    let coordinate = write_coordinate(py, dag_id, run_id, task_id, map_index.bind(py))?;
    let kwargs = set_options(py, dag_result, None)?;
    let msg = cls
        .getattr("_build_set_message")?
        .call((coordinate, map_index.bind(py), key, value), Some(&kwargs))?;
    cls.getattr("_send_set")?.call1((msg,))?;
    Ok(())
}

#[pyfunction(name = "aset")]
#[pyo3(signature = (cls, key, value, *, dag_id, task_id, run_id, map_index = default_map_index(), dag_result = false), text_signature = "(cls, key, value, *, dag_id, task_id, run_id, map_index=-1, dag_result=False)")]
fn base_xcom_aset<'py>(
    cls: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
    dag_id: &str,
    task_id: &str,
    run_id: &str,
    map_index: Py<PyAny>,
    dag_result: bool,
) -> PyResult<AsyncStep<'py>> {
    let py = cls.py();
    let map_index = map_index.bind(py);
    let coordinate = write_coordinate(py, dag_id, run_id, task_id, map_index)?;
    let pending = cls.call_method(
        "_abuild_set_message",
        (coordinate, map_index, key, value),
        Some(&set_options(py, dag_result, None)?),
    )?;
    async_send_step(pending, cls)
}

#[pyfunction(name = "_push")]
#[pyo3(signature = (cls, ti, key, value, *, dag_result = false, mapped_length = None))]
fn base_xcom_push(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    ti: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
    dag_result: bool,
    mapped_length: Option<Py<PyAny>>,
) -> PyResult<()> {
    let coordinate = module_attr(py, "_own_coordinate")?.call1((ti,))?;
    let map_index = module_attr(py, "_public_map_index")?.call1((ti,))?;
    let kwargs = set_options(
        py,
        dag_result,
        mapped_length.as_ref().map(|value| value.bind(py)),
    )?;
    let msg = cls
        .getattr("_build_set_message")?
        .call((coordinate, map_index, key, value), Some(&kwargs))?;
    cls.getattr("_send_set")?.call1((msg,))?;
    Ok(())
}

#[pyfunction(name = "_apush")]
#[pyo3(signature = (cls, ti, key, value, *, dag_result = false, mapped_length = None))]
fn base_xcom_apush<'py>(
    cls: &Bound<'py, PyAny>,
    ti: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
    dag_result: bool,
    mapped_length: Option<&Bound<'py, PyAny>>,
) -> PyResult<AsyncStep<'py>> {
    let py = cls.py();
    let coordinate = module_attr(py, "_own_coordinate")?.call1((ti,))?;
    let index = module_attr(py, "_public_map_index")?.call1((ti,))?;
    let pending = cls.call_method(
        "_abuild_set_message",
        (coordinate, index, key, value),
        Some(&set_options(py, dag_result, mapped_length)?),
    )?;
    async_send_step(pending, cls)
}

#[pyfunction(name = "_store")]
fn base_xcom_store(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    coordinate: &Bound<'_, PyAny>,
    map_index: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    let preferred = module_attr(py, "_is_preferred_over")?
        .call1((cls, "store_value", "serialize_value"))?
        .extract::<bool>()?;
    if preferred {
        Ok(cls
            .getattr("store_value")?
            .call1((coordinate, key, value))?
            .unbind())
    } else {
        let kwargs = kwargs(
            py,
            &[
                ("value", value.clone()),
                ("key", key.clone()),
                ("task_id", coordinate.getattr("task_id")?),
                ("dag_id", coordinate.getattr("dag_id")?),
                ("run_id", coordinate.getattr("run_id")?),
                ("map_index", map_index.clone()),
            ],
        )?;
        Ok(cls
            .getattr("serialize_value")?
            .call((), Some(&kwargs))?
            .unbind())
    }
}

#[pyfunction(name = "_build_set_message")]
#[pyo3(signature = (cls, coordinate, map_index, key, value, *, dag_result, mapped_length))]
fn base_xcom_build_set_message(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    coordinate: &Bound<'_, PyAny>,
    map_index: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
    dag_result: bool,
    mapped_length: Option<Py<PyAny>>,
) -> PyResult<Py<PyAny>> {
    let stored = cls
        .getattr("_store")?
        .call1((coordinate, map_index, key, value))?;
    let kwargs = set_options(
        py,
        dag_result,
        mapped_length.as_ref().map(|value| value.bind(py)),
    )?;
    Ok(cls
        .getattr("_make_set_message")?
        .call((coordinate, map_index, key, stored), Some(&kwargs))?
        .unbind())
}

#[pyfunction(name = "_abuild_set_message")]
#[pyo3(signature = (cls, coordinate, map_index, key, value, *, dag_result, mapped_length))]
fn base_xcom_abuild_set_message<'py>(
    cls: &Bound<'py, PyAny>,
    coordinate: &Bound<'py, PyAny>,
    map_index: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
    dag_result: bool,
    mapped_length: Option<&Bound<'py, PyAny>>,
) -> PyResult<AsyncStep<'py>> {
    let pending = to_thread(
        cls.getattr("_store")?,
        [
            coordinate.clone(),
            map_index.clone(),
            key.clone(),
            value.clone(),
        ],
    )?;
    let options = set_options(cls.py(), dag_result, mapped_length)?.unbind();
    let (cls, coordinate, map_index, key) = (
        cls.clone().unbind(),
        coordinate.clone().unbind(),
        map_index.clone().unbind(),
        key.clone().unbind(),
    );
    continue_with(pending, move |args| {
        let py = args.py();
        let msg = cls.bind(py).call_method(
            "_make_set_message",
            (
                coordinate.bind(py),
                map_index.bind(py),
                key.bind(py),
                args.get_item(0)?,
            ),
            Some(options.bind(py)),
        )?;
        Ok((msg, None))
    })
}

#[pyfunction(name = "_make_set_message")]
#[pyo3(signature = (coordinate, map_index, key, stored, *, dag_result, mapped_length))]
fn base_xcom_make_set_message(
    py: Python<'_>,
    coordinate: &Bound<'_, PyAny>,
    map_index: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    stored: &Bound<'_, PyAny>,
    dag_result: bool,
    mapped_length: Option<Py<PyAny>>,
) -> PyResult<Py<PyAny>> {
    let kwargs = kwargs(
        py,
        &[
            ("key", key.clone()),
            ("value", stored.clone()),
            ("dag_id", coordinate.getattr("dag_id")?),
            ("task_id", coordinate.getattr("task_id")?),
            ("run_id", coordinate.getattr("run_id")?),
            ("map_index", map_index.clone()),
            (
                "dag_result",
                dag_result.into_pyobject(py)?.to_owned().into_any(),
            ),
            (
                "mapped_length",
                mapped_length
                    .map(|value| value.into_bound(py))
                    .unwrap_or_else(|| py.None().into_bound(py)),
            ),
        ],
    )?;
    Ok(comms_attr(py, "SetXCom")?.call((), Some(&kwargs))?.unbind())
}

#[pyfunction(name = "_send_set")]
fn base_xcom_send_set(
    py: Python<'_>,
    _cls: &Bound<'_, PyAny>,
    msg: &Bound<'_, PyAny>,
) -> PyResult<()> {
    send_comms_message(py, msg)
}

#[pyfunction(name = "_asend_set")]
fn base_xcom_asend_set<'py>(
    _cls: &Bound<'py, PyAny>,
    msg: &Bound<'py, PyAny>,
) -> PyResult<AsyncStep<'py>> {
    let py = msg.py();
    let pending = supervisor_comms(py)?.call_method1("asend", (msg,))?;
    continue_with(pending, discard_result)
}

#[pyfunction(name = "_set_xcom_in_db")]
#[pyo3(signature = (cls, key, value, *, dag_id, task_id, run_id, map_index = default_map_index()), text_signature = "(cls, key, value, *, dag_id, task_id, run_id, map_index=-1)")]
fn base_xcom_set_in_db(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
    dag_id: &str,
    task_id: &str,
    run_id: &str,
    map_index: Py<PyAny>,
) -> PyResult<()> {
    let _ = cls;
    let kwargs = kwargs(
        py,
        &[
            ("key", key.clone()),
            ("value", value.clone()),
            ("dag_id", PyString::new(py, dag_id).into_any()),
            ("task_id", PyString::new(py, task_id).into_any()),
            ("run_id", PyString::new(py, run_id).into_any()),
            ("map_index", map_index.bind(py).clone()),
        ],
    )?;
    let msg = comms_attr(py, "SetXCom")?.call((), Some(&kwargs))?;
    send_comms_message(py, &msg)
}

#[pyfunction(name = "get_value")]
#[pyo3(signature = (cls, *, ti_key, key))]
fn base_xcom_get_value(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    ti_key: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    let kwargs = kwargs(
        py,
        &[
            ("key", key.clone()),
            ("task_id", ti_key.getattr("task_id")?),
            ("dag_id", ti_key.getattr("dag_id")?),
            ("run_id", ti_key.getattr("run_id")?),
            ("map_index", ti_key.getattr("map_index")?),
        ],
    )?;
    Ok(cls.getattr("get_one")?.call((), Some(&kwargs))?.unbind())
}

#[pyfunction(name = "aget_value")]
#[pyo3(signature = (cls, *, ti_key, key))]
fn base_xcom_aget_value<'py>(
    cls: &Bound<'py, PyAny>,
    ti_key: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
) -> PyResult<AsyncStep<'py>> {
    let py = cls.py();
    let kwargs = kwargs(
        py,
        &[
            ("key", key.clone()),
            ("task_id", ti_key.getattr("task_id")?),
            ("dag_id", ti_key.getattr("dag_id")?),
            ("run_id", ti_key.getattr("run_id")?),
            ("map_index", ti_key.getattr("map_index")?),
        ],
    )?;
    continue_with(cls.call_method("aget_one", (), Some(&kwargs))?, |args| {
        Ok((args.get_item(0)?, None))
    })
}

fn lookup_fields<'py>(
    py: Python<'py>,
    key: &Bound<'py, PyAny>,
    dag_id: &str,
    task_id: &str,
    run_id: &str,
) -> PyResult<Bound<'py, PyDict>> {
    let fields = PyDict::new(py);
    fields.set_item("key", key)?;
    fields.set_item("dag_id", dag_id)?;
    fields.set_item("task_id", task_id)?;
    fields.set_item("run_id", run_id)?;
    Ok(fields)
}

fn lookup_message<'py>(
    py: Python<'py>,
    fields: &Bound<'py, PyDict>,
    include_prior_dates: bool,
    previous_iteration: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let message_fields = fields.copy()?;
    message_fields.set_item("include_prior_dates", include_prior_dates)?;
    message_fields.set_item("previous_iteration", previous_iteration)?;
    comms_attr(py, "GetXCom")?.call((), Some(&message_fields))
}

fn expect_result(msg: &Bound<'_, PyAny>, name: &str) -> PyResult<()> {
    if msg.is_instance(&comms_attr(msg.py(), name)?)? {
        Ok(())
    } else {
        Err(PyTypeError::new_err(format!(
            "Expected {name}, received: {} {}",
            msg.get_type().str()?,
            msg.str()?
        )))
    }
}

fn has_xcom_value(msg: &Bound<'_, PyAny>, fields: &Bound<'_, PyDict>) -> PyResult<bool> {
    expect_result(msg, "XComResult")?;
    if !msg.getattr("value")?.is_none() {
        return Ok(true);
    }
    log_debug(msg.py(), "No XCom value found; defaulting to None.", fields)?;
    Ok(false)
}

#[pyfunction(name = "_get_xcom_db_ref")]
#[pyo3(signature = (cls, *, key, dag_id, task_id, run_id, map_index = None))]
fn base_xcom_get_db_ref(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    dag_id: &str,
    task_id: &str,
    run_id: &str,
    map_index: Option<Py<PyAny>>,
) -> PyResult<Py<PyAny>> {
    let _ = cls;
    let fields = lookup_fields(py, key, dag_id, task_id, run_id)?;
    fields.set_item("map_index", map_index)?;
    let request = comms_attr(py, "GetXCom")?.call((), Some(&fields))?;
    let msg = supervisor_comms(py)?.call_method1("send", (request,))?;
    expect_result(&msg, "XComResult")?;
    Ok(msg.unbind())
}

#[pyfunction(name = "get_one")]
#[pyo3(signature = (cls, *, key, dag_id, task_id, run_id, map_index = None, include_prior_dates = false, _previous_iteration = false))]
fn base_xcom_get_one(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    dag_id: &str,
    task_id: &str,
    run_id: &str,
    map_index: Option<Py<PyAny>>,
    include_prior_dates: bool,
    _previous_iteration: bool,
) -> PyResult<Py<PyAny>> {
    let fields = lookup_fields(py, key, dag_id, task_id, run_id)?;
    fields.set_item("map_index", map_index)?;
    let request = lookup_message(py, &fields, include_prior_dates, _previous_iteration)?;
    let msg = supervisor_comms(py)?.call_method1("send", (request,))?;
    if has_xcom_value(&msg, &fields)? {
        return Ok(cls.call_method1("_load", (msg,))?.unbind());
    }
    Ok(py.None())
}

#[pyfunction(name = "aget_one")]
#[pyo3(signature = (cls, *, key, dag_id, task_id, run_id, map_index = None, include_prior_dates = false))]
fn base_xcom_aget_one<'py>(
    cls: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
    dag_id: &str,
    task_id: &str,
    run_id: &str,
    map_index: Option<&Bound<'py, PyAny>>,
    include_prior_dates: bool,
) -> PyResult<AsyncStep<'py>> {
    let py = cls.py();
    let fields = lookup_fields(py, key, dag_id, task_id, run_id)?;
    fields.set_item(
        "map_index",
        map_index.map_or_else(|| py.None().into_bound(py), Clone::clone),
    )?;
    let request = lookup_message(py, &fields, include_prior_dates, false)?;
    let fields = fields.unbind();
    let cls = cls.clone().unbind();
    continue_with(
        supervisor_comms(py)?.call_method1("asend", (request,))?,
        move |args| {
            let py = args.py();
            let msg = args.get_item(0)?;
            if !has_xcom_value(&msg, fields.bind(py))? {
                return Ok((py.None().into_bound(py), None));
            }
            let loaded = to_thread(cls.bind(py).getattr("_load")?, [msg])?;
            continue_with(loaded, |args| Ok((args.get_item(0)?, None)))
        },
    )
}

fn slice_message<'py>(
    py: Python<'py>,
    key: &Bound<'py, PyAny>,
    dag_id: &str,
    task_id: &str,
    run_id: &str,
    include_prior_dates: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let fields = lookup_fields(py, key, dag_id, task_id, run_id)?;
    for field in ["start", "stop", "step"] {
        fields.set_item(field, py.None())?;
    }
    fields.set_item("include_prior_dates", include_prior_dates)?;
    comms_attr(py, "GetXComSequenceSlice")?.call((), Some(&fields))
}

fn slice_root<'py>(msg: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    expect_result(msg, "XComSequenceSliceResult")?;
    msg.getattr("root")
}

#[pyfunction(name = "get_all")]
#[pyo3(signature = (cls, *, key, dag_id, task_id, run_id, include_prior_dates = false))]
fn base_xcom_get_all(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    dag_id: &str,
    task_id: &str,
    run_id: &str,
    include_prior_dates: bool,
) -> PyResult<Py<PyAny>> {
    let request = slice_message(py, key, dag_id, task_id, run_id, include_prior_dates)?;
    let msg =
        supervisor_comms(py)?.call_method("send", (), Some(&kwargs(py, &[("msg", request)])?))?;
    let root = slice_root(&msg)?;
    if root.is_truthy()? {
        return Ok(cls.call_method1("_load_many", (root,))?.unbind());
    }
    Ok(py.None())
}

#[pyfunction(name = "aget_all")]
#[pyo3(signature = (cls, *, key, dag_id, task_id, run_id, include_prior_dates = false))]
fn base_xcom_aget_all<'py>(
    cls: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
    dag_id: &str,
    task_id: &str,
    run_id: &str,
    include_prior_dates: bool,
) -> PyResult<AsyncStep<'py>> {
    let py = cls.py();
    let request = slice_message(py, key, dag_id, task_id, run_id, include_prior_dates)?;
    let cls = cls.clone().unbind();
    continue_with(
        supervisor_comms(py)?.call_method("asend", (), Some(&kwargs(py, &[("msg", request)])?))?,
        move |args| {
            let py = args.py();
            let root = slice_root(&args.get_item(0)?)?;
            if !root.is_truthy()? {
                return Ok((py.None().into_bound(py), None));
            }
            let loaded = to_thread(cls.bind(py).getattr("_load_many")?, [root])?;
            continue_with(loaded, |args| Ok((args.get_item(0)?, None)))
        },
    )
}

#[pyfunction(name = "store_value")]
fn base_xcom_store_value(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    coordinate: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    let _ = (cls, coordinate, key);
    Ok(module_attr(py, "BaseXCom")?
        .getattr("serialize_value")?
        .call1((value,))?
        .unbind())
}

#[pyfunction(name = "load_value")]
fn base_xcom_load_value(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    stored: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    let wrapper = value_wrapper(py, stored)?;
    Ok(cls
        .getattr("deserialize_value")?
        .call1((wrapper,))?
        .unbind())
}

#[pyfunction(name = "_load_many")]
fn base_xcom_load_many(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    values: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    let result = PyList::empty(py);
    for value in values.try_iter()? {
        let wrapper = value_wrapper(py, &value?)?;
        result.append(cls.getattr("_load")?.call1((wrapper,))?)?;
    }
    Ok(result.into_any().unbind())
}

#[pyfunction(name = "_load")]
fn base_xcom_load(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    result: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    let preferred = module_attr(py, "_is_preferred_over")?
        .call1((cls, "load_value", "deserialize_value"))?
        .extract::<bool>()?;
    if preferred {
        Ok(cls
            .getattr("load_value")?
            .call1((result.getattr("value")?,))?
            .unbind())
    } else {
        Ok(cls.getattr("deserialize_value")?.call1((result,))?.unbind())
    }
}

#[pyfunction(name = "serialize_value")]
#[pyo3(signature = (value, *, key=None, task_id=None, dag_id=None, run_id=None, map_index=None))]
fn base_xcom_serialize_value(
    py: Python<'_>,
    value: &Bound<'_, PyAny>,
    key: Option<Py<PyAny>>,
    task_id: Option<Py<PyAny>>,
    dag_id: Option<Py<PyAny>>,
    run_id: Option<Py<PyAny>>,
    map_index: Option<Py<PyAny>>,
) -> PyResult<Py<PyAny>> {
    let _ = (key, task_id, dag_id, run_id, map_index);
    Ok(py
        .import("airflow.sdk.serde")?
        .getattr("serialize")?
        .call1((value,))?
        .unbind())
}

#[pyfunction(name = "deserialize_value")]
fn base_xcom_deserialize_value(py: Python<'_>, result: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    Ok(py
        .import("airflow.sdk.serde")?
        .getattr("deserialize")?
        .call1((result.getattr("value")?,))?
        .unbind())
}

#[pyfunction(name = "purge")]
#[pyo3(signature = (cls, xcom, *args))]
fn base_xcom_purge(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    xcom: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
) -> PyResult<Py<PyAny>> {
    let _ = (cls, xcom, args);
    Ok(py.None())
}

#[pyfunction(name = "delete")]
#[pyo3(signature = (cls, key, task_id, dag_id, run_id, map_index = None))]
fn base_xcom_delete(
    py: Python<'_>,
    cls: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    task_id: &str,
    dag_id: &str,
    run_id: &str,
    map_index: Option<Py<PyAny>>,
) -> PyResult<()> {
    let fields = lookup_fields(py, key, dag_id, task_id, run_id)?;
    fields.set_item("map_index", map_index)?;
    let xcom_result = cls.call_method("_get_xcom_db_ref", (), Some(&fields))?;
    let message = comms_attr(py, "DeleteXCom")?.call((), Some(&fields))?;
    send_comms_message(py, &message)?;
    cls.getattr("purge")?.call1((xcom_result,))?;
    Ok(())
}

fn protocol<'py>(
    py: Python<'py>,
    name: &str,
    typing: &Bound<'py, PyModule>,
    fields: &[(&str, &str)],
) -> PyResult<Bound<'py, PyAny>> {
    let base = typing.getattr("Protocol")?;
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__qualname__", name)?;
    let annotations = PyDict::new(py);
    for (field, annotation) in fields {
        annotations.set_item(field, annotation)?;
    }
    namespace.set_item("__annotations__", annotations)?;
    py.get_type::<pyo3::types::PyType>()
        .call1((name, (base,), namespace))
}

#[pyclass(dict, module = "airflow.sdk.bases.xcom")]
struct CoordinatePathMethod {
    function: Py<PyCFunction>,
}

#[pymethods]
impl CoordinatePathMethod {
    fn __get__<'py>(
        slf: &Bound<'py, Self>,
        instance: Option<&Bound<'py, PyAny>>,
        _owner: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        match instance {
            Some(instance) => slf
                .py()
                .import("types")?
                .getattr("MethodType")?
                .call1((slf, instance)),
            None => Ok(slf.as_any().clone()),
        }
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn __call__<'py>(
        &self,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let function = self.function.bind(args.py());
        if let Some(kwargs) = kwargs
            && let Some(receiver) = kwargs.get_item("self")?
        {
            if !args.is_empty() {
                return Err(PyTypeError::new_err(
                    "build_path() got multiple values for argument 'self'",
                ));
            }
            let kwargs = kwargs.copy()?;
            kwargs.del_item("self")?;
            return function.call((receiver,), Some(&kwargs));
        }
        function.call(args, kwargs)
    }
}

fn coordinate_class<'py>(
    py: Python<'py>,
    module: &Bound<'py, PyModule>,
) -> PyResult<Bound<'py, PyAny>> {
    let attrs = py.import("attrs")?;
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__qualname__", "XComCoordinate")?;
    namespace.set_item(
        "__doc__",
        "Coordinates of the task instance an XCom is written for.",
    )?;
    let annotations = PyDict::new(py);
    annotations.set_item("dag_id", "str")?;
    annotations.set_item("run_id", "str")?;
    annotations.set_item("task_id", "str")?;
    annotations.set_item("ti_id", "UUID | None")?;
    annotations.set_item("region_id", "UUID | None")?;
    annotations.set_item("region_index", "int | None")?;
    namespace.set_item("__annotations__", annotations)?;
    let field = attrs.getattr("field")?;
    for name in ["dag_id", "run_id", "task_id"] {
        namespace.set_item(name, field.call0()?)?;
    }
    for name in ["ti_id", "region_id", "region_index"] {
        namespace.set_item(
            name,
            field.call(
                (),
                Some(&kwargs(py, &[("default", py.None().into_bound(py))])?),
            )?,
        )?;
    }

    let function = wrap_pyfunction!(coordinate_build_path, module)?;
    let build_path = Bound::new(
        py,
        CoordinatePathMethod {
            function: function.clone().unbind(),
        },
    )?;
    build_path.setattr("__name__", "build_path")?;
    build_path.setattr("__wrapped__", function)?;
    build_path.setattr("__module__", MODULE_PATH)?;
    build_path.setattr("__qualname__", "XComCoordinate.build_path")?;
    build_path.setattr(
        "__doc__",
        "Build a byte-limited storage path for the given XCom key.",
    )?;
    namespace.set_item("build_path", build_path)?;

    let class = py
        .get_type::<pyo3::types::PyType>()
        .call1(("XComCoordinate", (), namespace))?;
    let class = attrs.getattr("frozen")?.call1((class,))?;
    class.setattr("__module__", MODULE_PATH)?;
    class.setattr("__qualname__", "XComCoordinate")?;
    Ok(class)
}

// Use a stateless async context decorator to produce a Python coroutine that
// awaits in the calling task. Rust drives the sequence of XCom operations.
fn async_decorator(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let contextlib = py.import("contextlib")?;
    let bases = (
        contextlib.getattr("AsyncContextDecorator")?,
        contextlib.getattr("nullcontext")?,
    );
    py.get_type::<PyType>()
        .call1(("_XComAsyncContext", bases, PyDict::new(py)))?
        .call0()
}

#[pyclass(module = "airflow.sdk.bases.xcom")]
struct XComAwait {
    await_value: Py<PyAny>,
    result: Option<Py<PyAny>>,
    pending: Option<(Py<PyAny>, Py<PyAny>)>,
}

#[pymethods]
impl XComAwait {
    fn __await__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    fn __iter__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    fn __next__(&mut self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        self.send(py.None().bind(py))
    }

    fn send(&mut self, value: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let args = PyTuple::new(value.py(), [value])?;
        self.advance("send", &args)
    }

    #[pyo3(signature = (*args))]
    fn throw(&mut self, args: &Bound<'_, PyTuple>) -> PyResult<Py<PyAny>> {
        self.advance("throw", args)
    }

    fn close(&mut self, py: Python<'_>) -> PyResult<()> {
        self.result = None;
        if let Some((pending, _)) = self.pending.take() {
            pending.bind(py).call_method0("close")?;
        }
        Ok(())
    }

    fn __traverse__(&self, visit: PyVisit<'_>) -> Result<(), PyTraverseError> {
        visit.call(&self.await_value)?;
        visit.call(&self.result)?;
        if let Some((pending, resume)) = &self.pending {
            visit.call(pending)?;
            visit.call(resume)?;
        }
        Ok(())
    }

    fn __clear__(&mut self) {
        self.result = None;
        self.pending = None;
    }
}

impl XComAwait {
    fn accept_step(&mut self, result: Bound<'_, PyAny>) -> PyResult<()> {
        let py = result.py();
        let (value, resume): (Py<PyAny>, Option<Py<PyAny>>) = result.extract()?;
        if let Some(resume) = resume {
            // Python performs the await, including generator-based coroutines
            // and forwarding exceptions into the underlying await iterator.
            let pending = self.await_value.bind(py).call1(((value,),))?;
            self.pending = Some((pending.unbind(), resume));
        } else {
            self.result = Some(value);
        }
        Ok(())
    }

    fn advance(&mut self, mut method: &str, args: &Bound<'_, PyTuple>) -> PyResult<Py<PyAny>> {
        let py = args.py();
        let mut args = args.clone();
        while let Some((pending, resume)) = self.pending.take() {
            match pending.bind(py).call_method1(method, &args) {
                Ok(yielded) => {
                    self.pending = Some((pending, resume));
                    return Ok(yielded.unbind());
                }
                Err(error) if error.is_instance_of::<PyStopIteration>(py) => {
                    let value = error.value(py).getattr("value")?;
                    let step = resume.bind(py).call1((value,)).map_err(|error| {
                        if error.is_instance_of::<PyStopIteration>(py) {
                            // An exception from a continuation is not an await result.
                            let runtime_error =
                                PyRuntimeError::new_err("coroutine raised StopIteration");
                            runtime_error.set_cause(py, Some(error));
                            runtime_error
                        } else {
                            error
                        }
                    })?;
                    self.accept_step(step)?;
                    method = "send";
                    args = PyTuple::new(py, [py.None()])?;
                }
                Err(error) => return Err(error),
            }
        }
        Err(PyStopIteration::new_err((self
            .result
            .take()
            .unwrap_or_else(|| py.None()),)))
    }
}

fn async_xcom_method<'py>(
    decorate: &Bound<'py, PyAny>,
    await_value: &Bound<'py, PyAny>,
    start: Bound<'py, PyCFunction>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = start.py();
    let start_step = start.clone().unbind();
    let await_value = await_value.clone().unbind();
    let call = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let mut pending = XComAwait {
            await_value: await_value.clone_ref(args.py()),
            result: None,
            pending: None,
        };
        pending.accept_step(start_step.bind(args.py()).call(args, kwargs)?)?;
        Bound::new(args.py(), pending).map(Bound::unbind)
    })?;
    let method = decorate.call1((call,))?;
    let name: String = start.getattr("__name__")?.extract()?;
    method.setattr("__name__", &name)?;
    method.setattr("__qualname__", format!("BaseXCom.{name}"))?;
    method.setattr("__module__", MODULE_PATH)?;
    method.setattr("__wrapped__", start)?;
    Ok(method)
}

fn base_xcom_class<'py>(
    py: Python<'py>,
    module: &Bound<'py, PyModule>,
) -> PyResult<Bound<'py, PyAny>> {
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__qualname__", "BaseXCom")?;
    namespace.set_item(
        "__doc__",
        "BaseXcom is an interface now to interact with XCom backends.",
    )?;
    namespace.set_item("XCOM_RETURN_KEY", "return_value")?;

    let builtins = py.import("builtins")?;
    let classmethod = builtins.getattr("classmethod")?;
    let staticmethod = builtins.getattr("staticmethod")?;
    let decorate = async_decorator(py)?;
    let first_item = py.import("operator")?.getattr("itemgetter")?.call1((0,))?;
    let await_value = decorate.call1((first_item,))?;
    macro_rules! async_method {
        ($name:literal, $function:ident) => {
            namespace.set_item(
                $name,
                classmethod.call1((async_xcom_method(
                    &decorate,
                    &await_value,
                    wrap_pyfunction!($function, module)?,
                )?,))?,
            )?;
        };
    }
    macro_rules! class_method {
        ($name:literal, $function:ident) => {
            namespace.set_item(
                $name,
                classmethod.call1((wrap_pyfunction!($function, module)?,))?,
            )?;
        };
    }
    macro_rules! static_method {
        ($name:literal, $function:ident) => {
            namespace.set_item(
                $name,
                staticmethod.call1((wrap_pyfunction!($function, module)?,))?,
            )?;
        };
    }

    class_method!("set", base_xcom_set);
    async_method!("aset", base_xcom_aset);
    class_method!("_push", base_xcom_push);
    async_method!("_apush", base_xcom_apush);
    class_method!("_store", base_xcom_store);
    class_method!("_build_set_message", base_xcom_build_set_message);
    async_method!("_abuild_set_message", base_xcom_abuild_set_message);
    static_method!("_make_set_message", base_xcom_make_set_message);
    class_method!("_send_set", base_xcom_send_set);
    async_method!("_asend_set", base_xcom_asend_set);
    class_method!("_set_xcom_in_db", base_xcom_set_in_db);
    class_method!("get_value", base_xcom_get_value);
    async_method!("aget_value", base_xcom_aget_value);
    class_method!("_get_xcom_db_ref", base_xcom_get_db_ref);
    class_method!("get_one", base_xcom_get_one);
    async_method!("aget_one", base_xcom_aget_one);
    class_method!("get_all", base_xcom_get_all);
    async_method!("aget_all", base_xcom_aget_all);
    class_method!("store_value", base_xcom_store_value);
    class_method!("load_value", base_xcom_load_value);
    class_method!("_load_many", base_xcom_load_many);
    class_method!("_load", base_xcom_load);
    static_method!("serialize_value", base_xcom_serialize_value);
    static_method!("deserialize_value", base_xcom_deserialize_value);
    class_method!("purge", base_xcom_purge);
    class_method!("delete", base_xcom_delete);

    Ok(py
        .get_type::<pyo3::types::PyType>()
        .call1(("BaseXCom", (), namespace))?)
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;

    for name in [
        "asyncio",
        "collections",
        "contextvars",
        "hashlib",
        "attrs",
        "structlog",
    ] {
        module.setattr(name, py.import(name)?)?;
    }
    module.setattr(
        "annotations",
        py.import("__future__")?.getattr("annotations")?,
    )?;
    let typing = py.import("typing")?;
    module.setattr("TYPE_CHECKING", typing.getattr("TYPE_CHECKING")?)?;
    module.setattr("Any", typing.getattr("Any")?)?;
    module.setattr("Protocol", typing.getattr("Protocol")?)?;
    module.setattr("quote", py.import("urllib.parse")?.getattr("quote")?)?;
    let uuid = py.import("uuid")?;
    module.setattr("UUID", uuid.getattr("UUID")?)?;
    module.setattr("uuid4", uuid.getattr("uuid4")?)?;

    module.setattr(
        "log",
        py.import("structlog")?.getattr("get_logger")?.call(
            (),
            Some(&kwargs(
                py,
                &[("logger_name", PyString::new(py, "task").into_any())],
            )?),
        )?,
    )?;

    let namedtuple = py.import("collections")?.getattr("namedtuple")?;
    let wrapper = namedtuple.call1((XCOM_VALUE_WRAPPER, "value"))?;
    wrapper.setattr("__module__", MODULE_PATH)?;
    module.setattr(XCOM_VALUE_WRAPPER, wrapper)?;
    module.setattr("XComCoordinate", coordinate_class(py, &module)?)?;

    module.setattr("_MAX_QUOTED_KEY_LENGTH", MAX_QUOTED_KEY_LENGTH)?;
    module.setattr("_MIN_READABLE_BYTES", MIN_READABLE_BYTES)?;
    module.setattr(
        "_build_object_name",
        wrap_pyfunction!(build_object_name, &module)?,
    )?;
    let ti_key = [
        ("dag_id", "str"),
        ("task_id", "str"),
        ("run_id", "str"),
        ("map_index", "int"),
    ];
    let owner = [
        ("id", "UUID"),
        ti_key[0],
        ti_key[1],
        ti_key[2],
        ("map_index", "int | None"),
        ("region_id", "UUID | None"),
        ("region_index", "int | None"),
    ];
    module.setattr(
        "_OwnTaskInstance",
        protocol(py, "_OwnTaskInstance", &typing, &owner)?,
    )?;
    module.setattr(
        "_current_trigger_ti",
        py.import("contextvars")?.getattr("ContextVar")?.call(
            ("airflow_current_trigger_ti",),
            Some(&kwargs(py, &[("default", py.None().into_bound(py))])?),
        )?,
    )?;
    module.setattr(
        "TIKeyProtocol",
        protocol(py, "TIKeyProtocol", &typing, &ti_key)?,
    )?;
    module.setattr("BaseXCom", base_xcom_class(py, &module)?)?;
    module.setattr(
        "_is_preferred_over",
        wrap_pyfunction!(is_preferred_over_py, &module)?,
    )?;
    module.setattr(
        "_is_legacy_xcom_backend",
        wrap_pyfunction!(is_legacy_xcom_backend, &module)?,
    )?;
    module.setattr(
        "_public_map_index",
        wrap_pyfunction!(public_map_index_py, &module)?,
    )?;
    module.setattr(
        "_own_coordinate",
        wrap_pyfunction!(own_coordinate_py, &module)?,
    )?;
    module.setattr(
        "_find_own_coordinate",
        wrap_pyfunction!(find_own_coordinate, &module)?,
    )?;
    Ok(module)
}

pub fn module<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyModule>> {
    if let Some(module) = XCOM_MODULE.get() {
        return Ok(module.bind(py).clone());
    }
    let module = create_module(py)?;
    let cached = XCOM_MODULE.get_or_init(|| module.clone().unbind());
    Ok(cached.bind(py).clone())
}
