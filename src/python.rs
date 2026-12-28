use crate::compat::cli::cli_entry;
use crate::compat::python::sdk::definitions::dag::{_queue_inline_task, _run_test_tasks};
use crate::compat::registration::airflow_module_replacements;
use crate::executor::{register_attempt, register_task_group, report_outcome};
use crate::scheduler;
use std::path::PathBuf;

use pyo3::prelude::*;

#[pyfunction]
fn _sqlite_path(url: &str, caller: &str) -> PyResult<PathBuf> {
    crate::sqlite::file_path(url).ok_or_else(|| {
        pyo3::exceptions::PyValueError::new_err(format!(
            "native {caller} requires a file-backed SQLite database"
        ))
    })
}

#[pyfunction]
fn version() -> PyResult<String> {
    Ok(env!("CARGO_PKG_VERSION").into())
}

#[pyfunction]
fn uuid7_hex() -> String {
    uuid::Uuid::now_v7().simple().to_string()
}

/// A Python module implemented in Rust.
#[pymodule]
fn _lowlevel(m: &Bound<'_, PyModule>) -> PyResult<()> {
    crate::compat::datamodels::install(m)?;
    crate::compat::python::api_fastapi::auth::install(m)?;
    m.add_function(wrap_pyfunction!(_run_test_tasks, m)?)?;
    m.add_function(wrap_pyfunction!(crate::compat::objects::_trigger_class, m)?)?;
    m.add_function(wrap_pyfunction!(_queue_inline_task, m)?)?;
    m.add_function(wrap_pyfunction!(
        crate::compat::local_dags::_collect_bundle,
        m
    )?)?;
    m.add_function(wrap_pyfunction!(_sqlite_path, m)?)?;
    m.add_function(wrap_pyfunction!(version, m)?)?;
    m.add_function(wrap_pyfunction!(cli_entry, m)?)?;
    m.add_function(wrap_pyfunction!(uuid7_hex, m)?)?;
    m.add_class::<scheduler::NativeScheduler>()?;
    m.add_function(wrap_pyfunction!(register_attempt, m)?)?;
    m.add_function(wrap_pyfunction!(register_task_group, m)?)?;
    m.add_function(wrap_pyfunction!(crate::task_payload::startup_pid, m)?)?;
    m.add_function(wrap_pyfunction!(crate::task_payload::normalize_outcome, m)?)?;
    m.add_function(wrap_pyfunction!(report_outcome, m)?)?;
    m.add_function(wrap_pyfunction!(airflow_module_replacements, m)?)?;
    Ok(())
}
