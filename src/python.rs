use std::ffi::OsString;
use std::path::PathBuf;

use crate::HEALTH_BODY;
use crate::asset;
use crate::base_auth_manager;
use crate::base_executor;
use crate::base_secrets;
use crate::branch;
use crate::chain_mapper;
use crate::cli::{self, Config, ServeMode, Subcommand};
use crate::connection;
use crate::context;
use crate::core_exceptions;
use crate::core_lineage;
use crate::deadline;
use crate::decorator;
use crate::decorators;
use crate::edges;
use crate::execution_context;
use crate::executor::{register_attempt, register_task_group, report_outcome};
use crate::hooks;
use crate::identity_mapper;
use crate::io_path;
use crate::lineage;
use crate::listener;
use crate::local_executor::drain_local_commands;
use crate::mappedoperator;
use crate::notifier;
use crate::operator;
use crate::operatorlink;
use crate::param;
use crate::partition_mapper;
use crate::policies;
use crate::resumablejobmixin;
use crate::retry_policy;
use crate::sdk_exceptions;
use crate::sdk_types;
use crate::sensor;
use crate::skipmixin;
use crate::state;
use crate::taskgroup;
use crate::timetable;
use crate::triggers;
use crate::variable;
use crate::wait_policy;
use crate::window;
use crate::xcom;
use crate::xcom_arg;
use crate::xcom_backend;
use crate::{plugins_manager, scheduler};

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

#[pyfunction]
fn airflow_module_replacements(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    let modules = PyDict::new(py);
    let loaded_modules = py.import("sys")?.getattr("modules")?;
    crate::importers::register_group(&modules, &loaded_modules)?;
    // Already-loaded providers may inherit the upstream executor base class.
    if !loaded_modules.contains(base_executor::MODULE_PATH)? {
        modules.set_item(base_executor::MODULE_PATH, base_executor::module(py)?)?;
    }
    // Airflow binds its public alias and backend subclasses during its import.
    // Keep that class hierarchy intact if Airflow was loaded before activation.
    if !loaded_modules.contains(base_secrets::MODULE_PATH)? {
        modules.set_item(base_secrets::MODULE_PATH, base_secrets::module(py)?)?;
    }
    modules.set_item(plugins_manager::MODULE_PATH, plugins_manager::module(py)?)?;
    modules.set_item(policies::MODULE_PATH, policies::module(py)?)?;
    modules.set_item(retry_policy::MODULE_PATH, retry_policy::module(py)?)?;
    // An already-imported DAG captures DeadlineAlert in its attrs validator.
    if !loaded_modules.contains(crate::dag::MODULE_PATH)? {
        modules.set_item(crate::dag::MODULE_PATH, crate::dag::module(py)?)?;
        modules.set_item(deadline::MODULE_PATH, deadline::module(py)?)?;
    }
    // BaseOperator and the legacy Label alias bind these objects at import time.
    if !loaded_modules.contains(edges::MODULE_PATH)? {
        modules.set_item(edges::MODULE_PATH, edges::module(py)?)?;
    }
    modules.set_item(context::MODULE_PATH, context::module(py)?)?;
    modules.set_item(
        execution_context::MODULE_PATH,
        execution_context::module(py)?,
    )?;
    modules.set_item(hooks::MODULE_PATH, hooks::module(py)?)?;
    // Preserve the base class already held by imported provider subclasses.
    if !loaded_modules.contains(hooks::sdk::MODULE_PATH)? {
        modules.set_item(hooks::sdk::MODULE_PATH, hooks::sdk::module(py)?)?;
    }
    // Provider subclasses and the SDK alias may already hold the upstream base.
    if !loaded_modules.contains(notifier::MODULE_PATH)? {
        modules.set_item(notifier::MODULE_PATH, notifier::module(py)?)?;
    }
    modules.set_item(operatorlink::MODULE_PATH, operatorlink::module(py)?)?;
    modules.set_item(state::MODULE_PATH, state::module(py)?)?;
    // DAG and already-created SDK timetables may hold the upstream base class.
    if !loaded_modules.contains(timetable::MODULE_PATH)? {
        modules.set_item(timetable::MODULE_PATH, timetable::module(py)?)?;
    }
    // The timetable encoder registers SDK interval types by identity.
    if !loaded_modules.contains(timetable::interval::MODULE_PATH)? {
        modules.set_item(
            timetable::interval::MODULE_PATH,
            timetable::interval::module(py)?,
        )?;
    }
    // Preserve SDK trigger identities if the DAG or timetable encoder has loaded them.
    if !loaded_modules.contains(timetable::trigger::MODULE_PATH)? {
        modules.set_item(
            timetable::trigger::MODULE_PATH,
            timetable::trigger::module(py)?,
        )?;
    }
    // Keep SDK timetable identities already registered with the serializer.
    if !loaded_modules.contains(timetable::assets::MODULE_PATH)? {
        modules.set_item(
            timetable::assets::MODULE_PATH,
            timetable::assets::module(py)?,
        )?;
    }
    modules.set_item(timetable::core::MODULE_PATH, timetable::core::module(py)?)?;
    // A preloaded mapper binds its policy factory, and Airflow's serializer
    // registers concrete mapper, policy and window classes by identity.
    if !loaded_modules.contains(partition_mapper::MODULE_PATH)? {
        modules.set_item(wait_policy::MODULE_PATH, wait_policy::module(py)?)?;
        modules.set_item(window::MODULE_PATH, window::module(py)?)?;
        modules.set_item(partition_mapper::MODULE_PATH, partition_mapper::module(py)?)?;
    }
    // Preserve the concrete class if an SDK caller or serializer already loaded it.
    if !loaded_modules.contains(identity_mapper::MODULE_PATH)? {
        modules.set_item(identity_mapper::MODULE_PATH, identity_mapper::module(py)?)?;
    }
    if !loaded_modules.contains(chain_mapper::MODULE_PATH)? {
        modules.set_item(chain_mapper::MODULE_PATH, chain_mapper::module(py)?)?;
    }
    // Imported providers and serializers may already hold these classes.
    if !loaded_modules.contains(triggers::MODULE_PATH)? {
        modules.set_item(triggers::MODULE_PATH, triggers::module(py)?)?;
    }
    // Keep Connection aliases coherent if a provider imported the class before activation.
    if !loaded_modules.contains(connection::MODULE_PATH)? {
        modules.set_item(connection::MODULE_PATH, connection::module(py)?)?;
    }
    // A provider may already hold the upstream Variable type.
    if !loaded_modules.contains(variable::MODULE_PATH)? {
        modules.set_item(variable::MODULE_PATH, variable::module(py)?)?;
    }
    // A configured backend may already subclass the upstream base.
    if !loaded_modules.contains(xcom::MODULE_PATH)? {
        modules.set_item(xcom::MODULE_PATH, xcom::module(py)?)?;
    }
    // Keep the SDK and provider aliases coherent when callers already hold these types.
    if !loaded_modules.contains(sdk_types::MODULE_PATH)? {
        modules.set_item(sdk_types::MODULE_PATH, sdk_types::module(py)?)?;
    }
    if !loaded_modules.contains(xcom_backend::MODULE_PATH)? {
        modules.set_item(xcom_backend::MODULE_PATH, xcom_backend::module(py)?)?;
    }
    // Keep the existing singleton and its listeners when core already imported it.
    if !loaded_modules.contains(listener::MODULE_PATH)? {
        modules.set_item(listener::MODULE_PATH, listener::module(py)?)?;
    }
    // DAGs, serializers, and providers can already hold the original classes.
    if !loaded_modules.contains(asset::MODULE_PATH)? {
        modules.set_item(asset::MODULE_PATH, asset::module(py)?)?;
    }
    if !loaded_modules.contains(asset::decorators::MODULE_PATH)? {
        modules.set_item(
            asset::decorators::MODULE_PATH,
            asset::decorators::module(py)?,
        )?;
    }
    // An already-loaded branching operator can hold the upstream mixin as a base.
    if !loaded_modules.contains(resumablejobmixin::MODULE_PATH)? {
        modules.set_item(
            resumablejobmixin::MODULE_PATH,
            resumablejobmixin::module(py)?,
        )?;
    }
    if !loaded_modules.contains(branch::MODULE_PATH)? {
        modules.set_item(branch::MODULE_PATH, branch::module(py)?)?;
    }
    if !loaded_modules.contains(sensor::MODULE_PATH)? {
        modules.set_item(sensor::MODULE_PATH, sensor::module(py)?)?;
    }
    if !loaded_modules.contains(skipmixin::MODULE_PATH)? {
        modules.set_item(skipmixin::MODULE_PATH, skipmixin::module(py)?)?;
    }
    // Preserve types already bound by SDK consumers and the core exception aliases.
    if !loaded_modules.contains(sdk_exceptions::MODULE_PATH)? {
        modules.set_item(sdk_exceptions::MODULE_PATH, sdk_exceptions::module(py)?)?;
    }
    // Core and providers may already have caught or bound the original classes.
    if !loaded_modules.contains(core_exceptions::MODULE_PATH)? {
        modules.set_item(core_exceptions::MODULE_PATH, core_exceptions::module(py)?)?;
    }
    // Lineage contexts and providers may already hold the upstream path class.
    if !loaded_modules.contains(io_path::MODULE_PATH)? {
        modules.set_item(io_path::MODULE_PATH, io_path::module(py)?)?;
    }
    // Provider aliases and readers may already hold the upstream collector or its singleton.
    if !loaded_modules.contains(lineage::MODULE_PATH)? {
        modules.set_item(lineage::MODULE_PATH, lineage::module(py)?)?;
    }
    if !loaded_modules.contains(core_lineage::MODULE_PATH)? {
        modules.set_item(core_lineage::MODULE_PATH, core_lineage::module(py)?)?;
    }
    // Preserve the class identities already held by DAGs and serializers.
    if !loaded_modules.contains(param::MODULE_PATH)? {
        modules.set_item(param::MODULE_PATH, param::module(py)?)?;
    }
    if !loaded_modules.contains(base_auth_manager::MODULE_PATH)? {
        modules.set_item(
            base_auth_manager::MODULE_PATH,
            base_auth_manager::module(py)?,
        )?;
    }
    // Already imported SDK consumers may hold the upstream XComArg types.
    if !loaded_modules.contains(xcom_arg::MODULE_PATH)? {
        modules.set_item(xcom_arg::MODULE_PATH, xcom_arg::module(py)?)?;
    }
    // Providers may already inherit the original class. Keep that hierarchy intact.
    if !loaded_modules.contains(operator::MODULE_PATH)? {
        modules.set_item(operator::MODULE_PATH, operator::module(py)?)?;
    }
    if !loaded_modules.contains(mappedoperator::MODULE_PATH)? {
        modules.set_item(mappedoperator::MODULE_PATH, mappedoperator::module(py)?)?;
    }
    if !loaded_modules.contains(decorator::MODULE_PATH)? {
        modules.set_item(decorator::MODULE_PATH, decorator::module(py)?)?;
    }
    // Keep any group classes already captured by DAGs and provider factories.
    if !loaded_modules.contains(taskgroup::MODULE_PATH)? {
        modules.set_item(taskgroup::MODULE_PATH, taskgroup::module(py)?)?;
    }
    decorators::legacy::register(&modules)?;
    if !loaded_modules.contains(decorators::MODULE_PATH)? {
        modules.set_item(
            decorators::condition::MODULE_PATH,
            decorators::condition::module(py)?,
        )?;
        modules.set_item(
            decorators::setup_teardown::MODULE_PATH,
            decorators::setup_teardown::module(py)?,
        )?;
        modules.set_item(
            decorators::task_group::MODULE_PATH,
            decorators::task_group::module(py)?,
        )?;
        modules.set_item(decorators::MODULE_PATH, decorators::module(py)?)?;
    }
    Ok(modules)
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
