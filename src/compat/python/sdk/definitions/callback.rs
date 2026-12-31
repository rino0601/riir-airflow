use pyo3::exceptions::{PyAttributeError, PyImportError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyString, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.callback";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();
type Object<'py> = Bound<'py, PyAny>;

#[pyfunction]
fn get_callback_path(cls: &Object<'_>, _callback: &Object<'_>) -> PyResult<String> {
    let py = cls.py();
    if _callback.is_callable() {
        cls.call_method1("verify_callable", (_callback,))?;
        return Ok(format!(
            "{}.{}",
            _callback.getattr("__module__")?,
            _callback.getattr("__qualname__")?
        ));
    }
    let path = _callback
        .extract::<String>()
        .map_err(|_| PyImportError::new_err("Expected a callback path"))?;
    let path = path.trim();
    if !crate::callback::valid_path(path) {
        return Err(PyImportError::new_err(format!(
            "Invalid callback path {path}"
        )));
    }
    if !_callback.is_instance(&module(py)?.getattr("_SerializedCallbackPath")?)? {
        match crate::compat::objects::loader(py)?.call_method1("import_string", (path,)) {
            Ok(callback) if callback.is_callable() => {
                cls.call_method1("verify_callable", (callback,))?;
            }
            Ok(_) => return Err(PyAttributeError::new_err(format!("{path} is not callable"))),
            Err(e) if e.is_instance_of::<PyImportError>(py) => (),
            Err(e) => return Err(e),
        }
    }
    Ok(path.to_owned())
}

#[pyfunction]
fn verify_callable(_cls: &Object<'_>, callback: &Object<'_>) {
    let _ = callback;
}

#[pyfunction]
fn verify_async(_cls: &Object<'_>, callback: &Object<'_>) -> PyResult<()> {
    if !callback
        .py()
        .import("inspect")?
        .call_method1("iscoroutinefunction", (callback,))?
        .is_truthy()?
        && !callback.hasattr("__await__")?
    {
        return Err(PyAttributeError::new_err("Expected an awaitable callback"));
    }
    Ok(())
}

#[pyfunction(signature=(obj, callback_callable, kwargs=None))]
fn init(
    obj: &Object<'_>,
    callback_callable: &Object<'_>,
    kwargs: Option<&Object<'_>>,
) -> PyResult<()> {
    obj.setattr(
        "path",
        obj.call_method1("get_callback_path", (callback_callable,))?,
    )?;
    if let Some(kwargs) = kwargs
        && kwargs.is_truthy()?
    {
        if kwargs.contains("context")? {
            return Err(PyValueError::new_err("context is reserved"));
        }
        return obj.setattr("kwargs", kwargs);
    }
    obj.setattr("kwargs", PyDict::new(obj.py()))
}

#[pyfunction(signature=(obj, callback_callable, kwargs=None, *, queue=None))]
fn init_async(
    obj: &Object<'_>,
    callback_callable: &Object<'_>,
    kwargs: Option<&Object<'_>>,
    queue: Option<&Object<'_>>,
) -> PyResult<()> {
    init(obj, callback_callable, kwargs)?;
    obj.setattr("queue", queue)
}

#[pyfunction(signature=(obj, callback_callable, kwargs=None, executor=None))]
fn init_sync(
    obj: &Object<'_>,
    callback_callable: &Object<'_>,
    kwargs: Option<&Object<'_>>,
    executor: Option<&Object<'_>>,
) -> PyResult<()> {
    init(obj, callback_callable, kwargs)?;
    obj.setattr("executor", executor)
}

#[pyfunction]
fn deserialize<'py>(
    cls: &Object<'py>,
    data: &Bound<'py, PyDict>,
    version: &Object<'py>,
) -> PyResult<Object<'py>> {
    let _ = version;
    let mut path = data.call_method1("pop", ("path",))?;
    if path.is_instance_of::<PyString>() {
        path = module(cls.py())?
            .getattr("_SerializedCallbackPath")?
            .call1((path,))?;
    }
    let args = data.copy()?;
    args.set_item("callback_callable", path)?;
    cls.call((), Some(&args))
}

#[pyfunction]
fn serialized_fields<'py>(cls: &Object<'py>) -> PyResult<Object<'py>> {
    cls.getattr("_fields")
}

#[pyfunction]
fn serialize<'py>(obj: &Object<'py>) -> PyResult<Bound<'py, PyDict>> {
    let data = PyDict::new(obj.py());
    for field in obj.call_method0("serialized_fields")?.try_iter()? {
        let field = field?.cast_into::<PyString>()?;
        data.set_item(&field, obj.getattr(&field)?)?;
    }
    Ok(data)
}

#[pyfunction]
fn equal(obj: &Object<'_>, other: &Object<'_>) -> PyResult<Py<PyAny>> {
    if !obj.get_type().is(&other.get_type()) {
        return Ok(obj.py().NotImplemented());
    }
    Ok(obj
        .call_method0("serialize")?
        .rich_compare(other.call_method0("serialize")?, pyo3::basic::CompareOp::Eq)?
        .unbind())
}

#[pyfunction]
fn hash(obj: &Object<'_>) -> PyResult<isize> {
    let py = obj.py();
    let sorted = py.import("builtins")?.getattr("sorted")?;
    let data = obj.call_method0("serialize")?;
    let mut items = Vec::new();
    for key in sorted.call1((&data,))?.try_iter()? {
        let key = key?;
        let mut value = data.get_item(&key)?;
        if value.is_instance_of::<PyDict>() {
            value = sorted.call1((value.call_method0("items")?,))?;
            value = py.get_type::<PyTuple>().call1((value,))?;
        }
        items.push((key, value));
    }
    PyTuple::new(py, items)?.hash()
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let class = py.get_type::<PyType>();
    let method = py.import("functools")?.getattr("partialmethod")?;
    let cm = py.import("builtins")?.getattr("classmethod")?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item("__slots__", PyTuple::empty(py))?;
    m.add(
        "_SerializedCallbackPath",
        class.call1(("_SerializedCallbackPath", (py.get_type::<PyString>(),), &ns))?,
    )?;
    ns.del_item("__slots__")?;
    ns.set_item("_fields", ("path", "kwargs"))?;
    ns.set_item("__init__", method.call1((wrap_pyfunction!(init, m)?,))?)?;
    ns.set_item("__hash__", method.call1((wrap_pyfunction!(hash, m)?,))?)?;
    ns.set_item("__eq__", method.call1((wrap_pyfunction!(equal, m)?,))?)?;
    ns.set_item(
        "serialize",
        method.call1((wrap_pyfunction!(serialize, m)?,))?,
    )?;
    for f in [
        wrap_pyfunction!(get_callback_path, m)?,
        wrap_pyfunction!(verify_callable, m)?,
        wrap_pyfunction!(deserialize, m)?,
        wrap_pyfunction!(serialized_fields, m)?,
    ] {
        ns.set_item(f.getattr("__name__")?, cm.call1((f,))?)?;
    }
    let base = class.call1(("Callback", (py.import("abc")?.getattr("ABC")?,), ns))?;
    m.add("Callback", &base)?;
    for (name, field, init) in [
        ("AsyncCallback", "queue", wrap_pyfunction!(init_async, m)?),
        ("SyncCallback", "executor", wrap_pyfunction!(init_sync, m)?),
    ] {
        let ns = PyDict::new(py);
        ns.set_item("__module__", MODULE_PATH)?;
        ns.set_item("_fields", ("path", "kwargs", field))?;
        ns.set_item("__init__", method.call1((init,))?)?;
        if field == "queue" {
            ns.set_item(
                "verify_callable",
                cm.call1((wrap_pyfunction!(verify_async, m)?,))?,
            )?;
        }
        m.add(name, class.call1((name, (&base,), ns))?)?;
    }
    m.add(
        "DEADLINE_CALLBACK_TYPES",
        (m.getattr("AsyncCallback")?, m.getattr("SyncCallback")?),
    )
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
