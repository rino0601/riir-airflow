use pyo3::exceptions::PyAttributeError;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyList, PyString};

use crate::sdk_exceptions::{_exception_path, _set_fields, format_message};

pub const MODULE_PATH: &str = "airflow.exceptions";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn _duplicate_dag_message<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        error.py(),
        "Ignoring DAG {} from {} - also found in {}",
        (
            error.getattr("dag_id")?,
            error.getattr("incoming")?,
            error.getattr("existing")?,
        ),
    )
}

#[pyfunction]
fn _duplicate_run_message<'py>(dag_run: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        dag_run.py(),
        "A DAG Run already exists for DAG {} with run id {}",
        (dag_run.getattr("dag_id")?, dag_run.getattr("run_id")?),
    )
}

#[pyfunction]
fn _syntax_message<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        error.py(),
        "{}. Line number: {!s},",
        (error.getattr("message")?, error.getattr("line_no")?),
    )
}

#[pyfunction]
fn _parse_message<'py>(
    error: &Bound<'py, PyAny>,
    is_tty: &Bound<'py, PyAny>,
    prepare_code_snippet: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyString>> {
    let py = error.py();
    let file_path = error.getattr("file_path")?;
    let parts = PyList::empty(py);
    parts.append(format_message(
        py,
        "{}\nFilename: {}\n\n",
        (error.getattr("msg")?, &file_path),
    )?)?;
    for (index, parse_error) in error.getattr("parse_errors")?.try_iter()?.enumerate() {
        let parse_error = parse_error?;
        parts.append(format_message(
            py,
            "==================== Parse error {:3} ====================\n{}\n",
            (index + 1, parse_error.getattr("message")?),
        )?)?;
        let line = parse_error.getattr("line_no")?;
        if line.is_truthy()? {
            parts.append(format_message(py, "Line number:  {}\n", (&line,))?)?;
            if is_tty.call0()?.is_truthy()? {
                let snippet = prepare_code_snippet.call1((&file_path, line))?;
                parts.append(format_message(py, "\n{}\n", (snippet,))?)?;
            }
        }
    }
    Ok(PyString::new(py, "")
        .call_method1("join", (parts,))?
        .cast_into()?)
}

#[pyfunction]
fn _result_error_message<'py>(cause: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        cause.py(),
        concat!(
            "Error deserializing result. Note that result deserialization ",
            "is not supported across major Python versions. Cause: {!s}"
        ),
        (cause,),
    )
}

#[pyfunction]
fn _deserialization_message<'py>(
    dag_id: &Bound<'py, PyAny>,
    message: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = dag_id.py();
    if message.is_truthy()? {
        Ok(message.clone())
    } else if dag_id.is_none() {
        Ok(PyString::new(py, "Missing Dag ID in serialized Dag").into_any())
    } else {
        Ok(format_message(
            py,
            "An unexpected error occurred while trying to deserialize Dag '{}'",
            (dag_id,),
        )?
        .into_any())
    }
}

#[pyfunction]
fn _deprecated_target<'py>(name: &Bound<'py, PyString>) -> PyResult<Bound<'py, PyString>> {
    if matches!(
        name.to_cow().as_deref(),
        Ok("AirflowDagCycleException"
            | "AirflowFailException"
            | "AirflowInactiveAssetInInletOrOutletException"
            | "AirflowSensorTimeout"
            | "AirflowSkipException"
            | "AirflowTaskTerminated"
            | "AirflowTaskTimeout"
            | "DagRunTriggerException"
            | "DownstreamTasksSkipped"
            | "DuplicateTaskIdFound"
            | "FailFastDagInvalidTriggerRule"
            | "ParamValidationError"
            | "TaskAlreadyInTaskGroup"
            | "TaskDeferralError"
            | "TaskDeferralTimeout"
            | "TaskDeferred"
            | "XComNotFound")
    ) {
        return format_message(name.py(), "airflow.sdk.exceptions.{}", (name,));
    }
    let message = format_message(
        name.py(),
        "module 'airflow.exceptions' has no attribute '{}'",
        (name,),
    )?;
    Err(PyErr::from_value(
        name.py().get_type::<PyAttributeError>().call1((message,))?,
    ))
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(_set_fields, module)?)?;
    module.add_function(wrap_pyfunction!(_exception_path, module)?)?;
    module.add_function(wrap_pyfunction!(_duplicate_dag_message, module)?)?;
    module.add_function(wrap_pyfunction!(_duplicate_run_message, module)?)?;
    module.add_function(wrap_pyfunction!(_syntax_message, module)?)?;
    module.add_function(wrap_pyfunction!(_parse_message, module)?)?;
    module.add_function(wrap_pyfunction!(_result_error_message, module)?)?;
    module.add_function(wrap_pyfunction!(_deserialization_message, module)?)?;
    module.add_function(wrap_pyfunction!(_deprecated_target, module)?)?;
    // CPython supplies exception subclassing, constructor binding, and pickling.
    module.py().run(
        &std::ffi::CString::new(include_str!("core_exceptions/declarations.py"))
            .expect("exception declarations contain no NUL"),
        Some(&module.dict()),
        None,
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
