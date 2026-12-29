use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{IntoPyDict, PyDict, PyString};

#[pyfunction]
fn validate_teams(
    _instance: &Bound<'_, PyAny>,
    attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    if value.is_none() {
        return Ok(());
    }
    for entry in value.try_iter()? {
        let entry = entry?;
        if !entry.is_instance_of::<PyString>()
            || !entry.is_truthy()?
            || entry.call_method0("isspace")?.is_truthy()?
        {
            return Err(PyValueError::new_err(format!(
                "Each entry in {} must be a non-empty string",
                attribute.getattr("name")?
            )));
        }
    }
    Ok(())
}

pub(super) fn fields<'py>(
    module: &Bound<'py, PyModule>,
    attrs: &Bound<'py, PyModule>,
    builtins: &Bound<'py, PyModule>,
) -> PyResult<Bound<'py, PyDict>> {
    let py = module.py();
    let namespace = PyDict::new(py);
    let field = attrs.getattr("field")?;
    let validator = wrap_pyfunction!(validate_teams, module)?;
    for (name, key, default) in [
        ("producer_teams", "factory", builtins.getattr("list")?),
        ("consumer_teams", "default", py.None().into_bound(py)),
    ] {
        let options = [(key, default)].into_py_dict(py)?;
        options.set_item("validator", &validator)?;
        namespace.set_item(name, field.call((), Some(&options))?)?;
    }
    let options = [("default", true)].into_py_dict(py)?;
    let validators = attrs.getattr("validators")?;
    options.set_item(
        "validator",
        validators.call_method1("instance_of", (builtins.getattr("bool")?,))?,
    )?;
    namespace.set_item("allow_global", field.call((), Some(&options))?)?;
    Ok(namespace)
}
