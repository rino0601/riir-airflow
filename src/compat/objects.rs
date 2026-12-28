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
