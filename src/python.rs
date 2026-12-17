use std::ffi::OsString;
use std::path::PathBuf;

use crate::HEALTH_BODY;
use crate::cli::{self, Config, ServeMode, Subcommand};
use crate::compat::python::airflow_module_replacements;
use crate::executor::{register_attempt, register_task_group, report_outcome};
use crate::local_executor::drain_local_commands;
use crate::scheduler;

use pyo3::exceptions::{PyKeyboardInterrupt, PyOSError, PySystemExit};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList, PyString};

const INVALID_MODE: &str = "Invalid parameter. Use 'prod' or 'dev'.";

/// Prints a message.
#[pyfunction]
fn hello() -> PyResult<String> {
    Ok("Hello from riir-airflow!".into())
}

#[pyfunction]
fn version() -> PyResult<String> {
    Ok(env!("CARGO_PKG_VERSION").into())
}

fn stdout(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("sys")?.getattr("stdout")
}

fn stderr(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("sys")?.getattr("stderr")
}

fn write_line(stream: &Bound<'_, PyAny>, message: &str) -> PyResult<()> {
    stream.call_method1("write", (format!("{message}\n"),))?;
    Ok(())
}

fn os_repr(py: Python<'_>, value: &OsString) -> PyResult<String> {
    let value: Bound<'_, PyString> = value.clone().into_pyobject(py)?;
    Ok(value.repr()?.to_str()?.to_owned())
}

fn format_show_mode(py: Python<'_>, mode: &OsString) -> PyResult<String> {
    Ok(format!("show \"settings.mode={}\"", os_repr(py, mode)?))
}

/// Resolve the Airflow mount path for the ASGI application.
#[pyfunction]
fn airflow_mount_path(mode: &Bound<'_, PyAny>) -> PyResult<Option<&'static str>> {
    Ok(mode.ne("dev")?.then_some("/airflow"))
}

/// Build the HTTP response for a successful health check.
#[pyfunction]
fn health_response(py: Python<'_>) -> (Bound<'_, PyBytes>, u16, &'static str) {
    (
        PyBytes::new(py, HEALTH_BODY.as_bytes()),
        200,
        "application/json",
    )
}

fn run_serve(py: Python<'_>, mode: &OsString, port: Option<u16>) -> PyResult<()> {
    let Some(serve_mode) = ServeMode::from_mode(mode) else {
        write_line(&stdout(py)?, INVALID_MODE)?;
        return Ok(());
    };
    let port = port.unwrap_or_else(|| serve_mode.default_port());
    let mode = match serve_mode {
        ServeMode::Prod => "prod",
        ServeMode::Dev => "dev",
    };
    match py.detach(move || crate::http::serve(port, mode)) {
        Ok(()) => Ok(()),
        Err(error) if error.is_instance_of::<PyKeyboardInterrupt>(py) => Ok(()),
        Err(error) if error.is_instance_of::<PyOSError>(py) => {
            let message = error.value(py).str()?.to_string_lossy().into_owned();
            Err(PySystemExit::new_err(message))
        }
        Err(error) => Err(error),
    }
}

fn run_scheduler_status(py: Python<'_>, database: OsString) -> PyResult<()> {
    let path = PathBuf::from(&database);
    match py.detach(|| scheduler::status(&path)) {
        Ok(status) => write_line(&stdout(py)?, &status.to_string()),
        Err(error) => {
            let database = os_repr(py, &database)?;
            write_line(
                &stderr(py)?,
                &format!("Cannot read scheduler status from {database}: {error}"),
            )?;
            Err(PySystemExit::new_err(1))
        }
    }
}

fn collect_local_dags(py: Python<'_>) -> PyResult<(Bound<'_, PyDict>, Bound<'_, PyDict>)> {
    py.import("airflow.providers_manager")?
        .getattr("ProvidersManager")?
        .call0()?
        .call_method0("initialize_providers_configuration")?;
    let bag = py
        .import("airflow.dag_processing.dagbag")?
        .getattr("DagBag")?
        .call0()?;
    Ok((
        bag.getattr("dags")?.cast_into::<PyDict>()?,
        bag.getattr("import_errors")?.cast_into::<PyDict>()?,
    ))
}

fn run_dags(py: Python<'_>, import_errors: bool, output: &str) -> PyResult<()> {
    // DAG code can print during import. Keep those messages off the data stream.
    let sys = py.import("sys")?;
    let out = stdout(py)?;
    sys.setattr("stdout", stderr(py)?)?;
    let result = collect_local_dags(py);
    sys.setattr("stdout", &out)?;
    let (dags, errors) = result?;

    let mut rows = Vec::new();
    let source = if import_errors { &errors } else { &dags };
    for (key, value) in source.iter() {
        let key = key.extract::<String>()?;
        let detail = if import_errors {
            value.extract::<String>()?
        } else {
            value.getattr("fileloc")?.extract::<String>()?
        };
        rows.push((key, detail));
    }
    rows.sort_unstable();

    let data = PyList::empty(py);
    for (key, detail) in rows {
        let row = PyDict::new(py);
        if import_errors {
            row.set_item("filepath", key)?;
            row.set_item("error", detail)?;
        } else {
            row.set_item("dag_id", key)?;
            row.set_item("fileloc", detail)?;
        }
        data.append(row)?;
    }
    py.import("airflow.cli.simple_table")?
        .getattr("AirflowConsole")?
        .call0()?
        .call_method1("print_as", (data, output))?;

    if !errors.is_empty() {
        if !import_errors {
            write_line(
                &stderr(py)?,
                "Failed to load all files. Run `riir-airflow dags list-import-errors` for details.",
            )?;
        }
        return Err(PySystemExit::new_err(1));
    }
    Ok(())
}

/// Parse and execute the installed CLI in Rust.
#[pyfunction]
fn cli_entry(py: Python<'_>, args: Vec<OsString>, program: &str) -> PyResult<()> {
    let Config { mode, command } = match cli::parse(args, program) {
        Ok(config) => config,
        Err(exit) => {
            let stream = if exit.code == 0 {
                stdout(py)?
            } else {
                stderr(py)?
            };
            stream.call_method1("write", (exit.message,))?;
            return Err(PySystemExit::new_err(exit.code));
        }
    };
    match command {
        Subcommand::Show => write_line(&stdout(py)?, &format_show_mode(py, &mode)?),
        Subcommand::Serve { port } => run_serve(py, &mode, port),
        Subcommand::SchedulerStatus { database } => run_scheduler_status(py, database),
        Subcommand::Dags {
            import_errors,
            output,
        } => run_dags(py, import_errors, &output),
    }
}

#[pyfunction]
fn settings_mode() -> OsString {
    cli::settings_mode()
}

/// A Python module implemented in Rust.
#[pymodule]
fn _lowlevel(m: &Bound<'_, PyModule>) -> PyResult<()> {
    crate::datamodels::install(m)?;
    m.add_function(wrap_pyfunction!(hello, m)?)?;
    m.add_function(wrap_pyfunction!(drain_local_commands, m)?)?;
    m.add_function(wrap_pyfunction!(crate::dag_test::_run_test_tasks, m)?)?;
    m.add_function(wrap_pyfunction!(crate::dag_test::_queue_inline_task, m)?)?;
    m.add_function(wrap_pyfunction!(version, m)?)?;
    m.add_function(wrap_pyfunction!(airflow_mount_path, m)?)?;
    m.add_function(wrap_pyfunction!(health_response, m)?)?;
    m.add_function(wrap_pyfunction!(cli_entry, m)?)?;
    m.add_class::<scheduler::NativeScheduler>()?;
    m.add_function(wrap_pyfunction!(register_attempt, m)?)?;
    m.add_function(wrap_pyfunction!(register_task_group, m)?)?;
    m.add_function(wrap_pyfunction!(report_outcome, m)?)?;
    m.add_function(wrap_pyfunction!(settings_mode, m)?)?;
    m.add_function(wrap_pyfunction!(airflow_module_replacements, m)?)?;
    Ok(())
}
