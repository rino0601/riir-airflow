use std::sync::OnceLock;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyModule, PyTuple};

use crate::compat::class::native_method;

pub const MODULE_PATH: &str = "airflow.sdk.bases.timetable";

static TIMETABLE_MODULE: OnceLock<Py<PyModule>> = OnceLock::new();

pub(crate) fn defaults(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    let attrs = PyDict::new(py);
    attrs.set_item("can_be_scheduled", true)?;
    attrs.set_item("active_runs_limit", py.None())?;
    attrs.set_item("asset_triggered", false)?;
    attrs.set_item("asset_gated", false)?;
    attrs.set_item("partitioned_at_runtime", false)?;
    Ok(attrs)
}

fn create_class<'py>(
    py: Python<'py>,
    module: &Bound<'py, PyModule>,
) -> PyResult<Bound<'py, PyAny>> {
    let attrs = PyDict::new(py);
    attrs.set_item("__module__", MODULE_PATH)?;
    attrs.set_item("__qualname__", "BaseTimetable")?;
    attrs.set_item(
        "__doc__",
        "Base class inherited by all user-facing timetables.",
    )?;
    attrs.update(defaults(py)?.as_mapping())?;
    attrs.set_item("asset_condition", py.None())?;

    let inspect = py.import("inspect")?;
    let parameter = inspect.getattr("Parameter")?;
    let receiver = parameter.call1(("self", parameter.getattr("POSITIONAL_OR_KEYWORD")?))?;
    let signature = inspect.getattr("Signature")?.call1(((receiver,),))?;
    let validate = native_method(&signature, None)?;
    validate.setattr("__name__", "validate")?;
    validate.setattr("__qualname__", "BaseTimetable.validate")?;
    validate.setattr("__module__", MODULE_PATH)?;
    validate.setattr("__globals__", module.dict())?;
    validate.setattr("__annotations__", PyDict::new(py))?;
    validate.setattr("__doc__", "Validate the timetable is correctly specified.")?;
    attrs.set_item("validate", validate)?;

    // Let Python own the instance layout and GC for multiple inheritance.
    py.import("builtins")?
        .getattr("type")?
        .call1(("BaseTimetable", PyTuple::empty(py), attrs))
}

pub fn module<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyModule>> {
    if let Some(module) = TIMETABLE_MODULE.get() {
        return Ok(module.bind(py).clone());
    }
    let module = create_module(py)?;
    let cached = TIMETABLE_MODULE.get_or_init(|| module.clone().unbind());
    Ok(cached.bind(py).clone())
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.add("BaseTimetable", create_class(py, module)?)?;
    Ok(())
}
