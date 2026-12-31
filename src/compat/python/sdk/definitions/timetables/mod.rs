pub(crate) mod assets;
pub(crate) mod interval;
pub(crate) mod trigger;

use pyo3::prelude::*;
use pyo3::types::PyDict;

fn invalid(py: Python<'_>, reason: &str) -> PyResult<()> {
    Err(PyErr::from_value(
        py.import("airflow.sdk.exceptions")?
            .getattr("AirflowTimetableInvalid")?
            .call1((reason,))?,
    ))
}

#[pyfunction]
fn validate_cron(schedule: &Bound<'_, PyAny>) -> PyResult<()> {
    let expression = schedule.getattr("expression")?.extract::<String>()?;
    match crate::cron::validate(&expression) {
        Ok(()) => Ok(()),
        Err(reason) => invalid(schedule.py(), &reason),
    }
}

#[pyfunction]
fn expand_preset(expression: &str) -> String {
    crate::cron::expand(expression).to_owned()
}

#[pyfunction]
fn validate_delta(schedule: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = schedule.py();
    let now = py
        .import("datetime")?
        .getattr("datetime")?
        .call_method0("now")?;
    if now.add(schedule.getattr("delta")?)?.le(&now)? {
        return invalid(py, "schedule interval must be positive");
    }
    Ok(())
}

fn schedule_fields<'py>(module: &Bound<'py, PyModule>, cron: bool) -> PyResult<Bound<'py, PyDict>> {
    let py = module.py();
    let ns = PyDict::new(py);
    ns.set_item("__module__", module.name()?)?;
    let field = py.import("attrs")?.getattr("field")?;
    let validate = if cron {
        let options = PyDict::new(py);
        options.set_item("converter", wrap_pyfunction!(expand_preset, module)?)?;
        ns.set_item("expression", field.call((), Some(&options))?)?;
        ns.set_item("timezone", field.call0()?)?;
        wrap_pyfunction!(validate_cron, module)?
    } else {
        ns.set_item("delta", field.call0()?)?;
        wrap_pyfunction!(validate_delta, module)?
    };
    ns.set_item(
        "validate",
        py.import("functools")?
            .call_method1("partialmethod", (validate,))?,
    )?;
    Ok(ns)
}
