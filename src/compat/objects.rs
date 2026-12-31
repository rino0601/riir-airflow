use pyo3::{
    prelude::*,
    types::{PyString, PyType},
};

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

// Keep this module private to the interpreter boundary. The dependency checker
// sees the dotted argument at every call_method1("import_string", ...) site.
pub(super) fn loader(py: Python<'_>) -> PyResult<&Bound<'_, PyModule>> {
    static LOADER: pyo3::sync::PyOnceLock<Py<PyModule>> = pyo3::sync::PyOnceLock::new();
    LOADER
        .get_or_try_init(py, || {
            let module = PyModule::new(py, "_objects")?;
            module.add_function(wrap_pyfunction!(import_string, &module)?)?;
            Ok::<_, PyErr>(module.unbind())
        })
        .map(|module| module.bind(py))
}

#[pyfunction]
fn import_string<'py>(dotted: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    use pyo3::exceptions::{PyAttributeError, PyImportError, PyTypeError};
    let py = dotted.py();
    let parts = dotted
        .call_method1("rsplit", (".", 1))?
        .extract::<Vec<String>>()?;
    let [path, name] = parts.as_slice() else {
        return Err(PyImportError::new_err(format!(
            "{dotted} doesn't look like a module path"
        )));
    };
    if path.starts_with('.') {
        return Err(PyTypeError::new_err(format!(
            "the 'package' argument is required to perform a relative import for '{path}'"
        )));
    }
    py.import(path)?.getattr(name).map_err(|error| {
        if error.is_instance_of::<PyAttributeError>(py) {
            PyImportError::new_err(format!(
                "Module \"{path}\" does not define a \"{name}\" attribute/class"
            ))
        } else {
            error
        }
    })
}

#[pyfunction]
pub(crate) fn _trigger_class<'py>(message: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    loader(message.py())?.call_method1("import_string", (message.getattr("classpath")?,))
}

pub(super) fn warn_redirect(
    py: Python<'_>,
    module: &str,
    name: &str,
    target: &str,
) -> PyResult<()> {
    let warning = py.import("airflow")?.getattr("DeprecatedImportWarning")?;
    let message = format!("{module}.{name} is deprecated. Use {target} instead.");
    py.import("warnings")?
        .call_method1("warn", (message, warning, 1))?;
    Ok(())
}
