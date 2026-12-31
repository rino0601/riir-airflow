use crate::compat::cli::cli_entry;
use crate::compat::python::sdk::definitions::dag::{
    _execute_local_task, _queue_inline_task, _run_test_tasks,
};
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
    crate::compat::operator_resources::install(m)?;
    m.add_function(wrap_pyfunction!(
        crate::compat::timezone::_coerce_datetime,
        m
    )?)?;
    crate::compat::python::api_fastapi::auth::install(m)?;
    m.add_function(wrap_pyfunction!(
        crate::compat::python::sdk::definitions::dag::_create_manual_run,
        m
    )?)?;
    m.add_function(wrap_pyfunction!(_execute_local_task, m)?)?;
    m.add_function(wrap_pyfunction!(_run_test_tasks, m)?)?;
    m.add_function(wrap_pyfunction!(crate::compat::objects::_trigger_class, m)?)?;
    m.add_function(wrap_pyfunction!(_queue_inline_task, m)?)?;
    m.add_function(wrap_pyfunction!(
        crate::compat::local_dags::_collect_bundle,
        m
    )?)?;
    m.add_function(wrap_pyfunction!(
        crate::compat::local_dags::_prepare_local_bundle,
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

// Standalone imports synthesize every parent, whereas installed Airflow owns them.
pub(crate) fn validate_registration(name: &str, standalone: bool) -> Result<(), String> {
    use std::{collections::HashMap, sync::LazyLock};

    static LAYOUT: LazyLock<HashMap<String, bool>> = LazyLock::new(|| {
        let mut paths = HashMap::new();
        for line in include_str!("../mise/compat-python-layout.txt").lines() {
            if line.starts_with('#') || !line.ends_with(".py") {
                continue;
            }
            let path = format!("airflow/{line}");
            let package = path.ends_with("/__init__.py");
            let name = path
                .trim_end_matches("/__init__.py")
                .trim_end_matches(".py");
            paths.insert(name.replace('/', "."), package);
        }
        paths
    });

    // Public aliases are registered by the replacing module, without their own files.
    let alias = matches!(
        name,
        "airflow.decorators" | "airflow.decorators.base" | "airflow.lineage"
    );
    let adapter = !standalone
        && matches!(
            name,
            "airflow._shared.providers_discovery" | "airflow.sdk._shared.providers_discovery"
        );
    if !alias && !adapter && !LAYOUT.contains_key(name) {
        return Err(format!("Unapproved Airflow module: {name}"));
    }
    if standalone {
        for (index, _) in name.match_indices('.') {
            let parent = &name[..index];
            if parent != "airflow.decorators" && LAYOUT.get(parent) != Some(&true) {
                return Err(format!("Unapproved Airflow package: {parent}"));
            }
        }
    }
    Ok(())
}
