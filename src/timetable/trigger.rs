use std::sync::OnceLock;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyInt, PyList, PyModule, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.timetables.trigger";

static MODULE: OnceLock<Py<PyModule>> = OnceLock::new();

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    if let Some(module) = MODULE.get() {
        return Ok(module.bind(py).clone());
    }
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(MODULE.get_or_init(|| module.unbind()).bind(py).clone())
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(_cron_timetables, module)?)?;
    module.add_function(wrap_pyfunction!(_validate_run_offset, module)?)?;

    // attrs owns the Python instance layout, signatures and generated methods.
    let source = std::ffi::CString::new(include_str!("trigger_types.py"))
        .expect("Python class source has no NUL");
    module
        .py()
        .run(source.as_c_str(), Some(&module.dict()), None)
}

#[pyfunction]
fn _cron_timetables<'py>(
    timetable_class: &Bound<'py, PyAny>,
    crons: &Bound<'py, PyTuple>,
    timezone: &Bound<'py, PyAny>,
    interval: &Bound<'py, PyAny>,
    run_immediately: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyList>> {
    if crons.is_empty() {
        return Err(PyValueError::new_err("cron expression required"));
    }
    let py = crons.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("interval", interval)?;
    kwargs.set_item("run_immediately", run_immediately)?;
    let timetables = PyList::empty(py);
    for cron in crons {
        timetables.append(timetable_class.call((cron, timezone), Some(&kwargs))?)?;
    }
    Ok(timetables)
}

#[pyfunction]
fn _validate_run_offset(run_offset: &Bound<'_, PyAny>) -> PyResult<()> {
    if run_offset.is_none() || run_offset.is_instance(&run_offset.py().get_type::<PyInt>())? {
        return Ok(());
    }
    Err(PyValueError::new_err(
        "Run offset other than integer not supported yet.",
    ))
}
