use pyo3::{
    exceptions::{PyAttributeError, PyImportError},
    prelude::*,
    types::{PyString, PyType},
};

// Keep Python's rsplit protocol, including AttributeError for null hook paths.
#[pyfunction(name = "_import_object")]
pub(crate) fn import_object<'py>(path: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = path.py();
    let parts = path.call_method1("rsplit", (".", 1))?;
    if parts.len()? != 2 {
        return Err(PyImportError::new_err(format!(
            "{path} doesn't look like a module path"
        )));
    }
    let module = parts.get_item(0)?;
    let name = parts.get_item(1)?;
    let target = py
        .import("importlib")?
        .call_method1("import_module", (&module,))?;
    match target.getattr(name.cast::<PyString>()?) {
        Err(error) if error.is_instance_of::<PyAttributeError>(py) => Err(PyImportError::new_err(
            format!("Module \"{module}\" does not define a \"{name}\" attribute/class"),
        )),
        result => result,
    }
}

// Plugin registries and timetable names use the importable (short) callable name.
pub(super) fn qualname<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    if value.is_callable() && value.hasattr("__module__")? && value.hasattr("__name__")? {
        let module = value.getattr("__module__")?;
        let name = value.getattr("__name__")?;
        return Ok(PyString::new(value.py(), &format!("{module}.{name}")).into_any());
    }
    let class = if value.is_instance_of::<PyType>() {
        value.clone()
    } else {
        value.get_type().into_any()
    };
    let name = class.getattr("__qualname__")?;
    let module = class.getattr("__module__")?;
    if module.is_truthy()? && module.ne("__builtin__")? {
        return Ok(PyString::new(value.py(), &format!("{module}.{name}")).into_any());
    }
    Ok(name)
}
