use std::ffi::OsString;
use std::path::PathBuf;

use crate::cli::{self, Config, ServeMode, Subcommand};
use crate::scheduler;

use pyo3::exceptions::{PyKeyboardInterrupt, PyOSError, PySystemExit};
use pyo3::prelude::*;
use pyo3::types::PyString;

const INVALID_MODE: &str = "Invalid parameter. Use 'prod' or 'dev'.";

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

fn activate_compat(py: Python<'_>) -> PyResult<()> {
    py.import("riir_airflow._bootstrap")?
        .call_method0("activate")?;
    Ok(())
}

fn run_serve(py: Python<'_>, mode: &OsString, port: Option<u16>) -> PyResult<()> {
    let Some(serve_mode) = ServeMode::from_mode(mode) else {
        write_line(&stdout(py)?, INVALID_MODE)?;
        return Ok(());
    };
    let port = port.unwrap_or_else(|| serve_mode.default_port());
    // Tokio and Python both receive SIGINT. Consume the pending Python signal
    // here even when there is no ASGI shutdown to re-enter the interpreter.
    let served = py.detach(move || crate::http::serve(port));
    match served.and_then(|()| py.check_signals()) {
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

fn run_dags(py: Python<'_>, import_errors: bool, output: &str) -> PyResult<()> {
    // DAG code can print during import. Keep those messages off the data stream.
    let sys = py.import("sys")?;
    let out = stdout(py)?;
    sys.setattr("stdout", stderr(py)?)?;
    let result = super::local_dags::collect(py);
    sys.setattr("stdout", &out)?;
    let collection = result?;
    write_line(&out, &collection.render(import_errors, output))?;

    if !collection.errors.is_empty() {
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
pub(crate) fn cli_entry(py: Python<'_>, args: Vec<OsString>, program: &str) -> PyResult<()> {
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
        Subcommand::DagProcessor => {
            activate_compat(py)?;
            let conf = py.import("airflow.configuration")?.getattr("conf")?;
            let url: String = conf
                .call_method1("get", ("database", "sql_alchemy_conn"))?
                .extract()?;
            let database = crate::python::_sqlite_path(&url, "DAG processor")?;
            super::local_dags::_prepare_local_bundle(py, &database.to_string_lossy(), None)?;
            Ok(())
        }
        Subcommand::TaskWorker {
            database,
            run,
            attempt,
        } => {
            activate_compat(py)?;
            super::python::sdk::definitions::dag::execute_local_task(
                py,
                &database,
                run,
                &attempt.simple().to_string(),
            )
        }
        Subcommand::TaskSupervisor {
            database,
            generation,
            lease_fd,
        } => {
            activate_compat(py)?;
            py.import("riir_airflow._task_runtime")?
                .call_method1("run", (database, generation.simple().to_string(), lease_fd))?;
            Ok(())
        }
        Subcommand::Show => write_line(&stdout(py)?, &format_show_mode(py, &mode)?),
        Subcommand::Serve { port } => run_serve(py, &mode, port),
        Subcommand::Scheduler => scheduler::run(py),
        Subcommand::SchedulerStatus { database } => run_scheduler_status(py, database),
        Subcommand::Dags {
            import_errors,
            output,
        } => {
            activate_compat(py)?;
            run_dags(py, import_errors, &output)
        }
    }
}
