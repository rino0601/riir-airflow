use super::python::api_fastapi::auth::managers::base_auth_manager;
use super::python::exceptions as core_exceptions;
use super::python::executors::base_executor;
use super::python::hooks::base as hooks;
use super::python::listeners::listener;
use super::python::plugins_manager;
use super::python::policies;
use super::python::sdk::bases::branch;
use super::python::sdk::bases::decorator;
use super::python::sdk::bases::notifier;
use super::python::sdk::bases::operator;
use super::python::sdk::bases::operatorlink;
use super::python::sdk::bases::resumablejobmixin;
use super::python::sdk::bases::sensor;
use super::python::sdk::bases::skipmixin;
use super::python::sdk::bases::timetable;
use super::python::sdk::bases::xcom;
use super::python::sdk::definitions::asset;
use super::python::sdk::definitions::connection;
use super::python::sdk::definitions::context;
use super::python::sdk::definitions::deadline;
use super::python::sdk::definitions::decorators;
use super::python::sdk::definitions::edges;
use super::python::sdk::definitions::mappedoperator;
use super::python::sdk::definitions::param;
use super::python::sdk::definitions::partition_mappers::base as partition_mapper;
use super::python::sdk::definitions::partition_mappers::chain as chain_mapper;
use super::python::sdk::definitions::partition_mappers::identity as identity_mapper;
use super::python::sdk::definitions::partition_mappers::wait_policy;
use super::python::sdk::definitions::partition_mappers::window;
use super::python::sdk::definitions::retry_policy;
use super::python::sdk::definitions::taskgroup;
use super::python::sdk::definitions::variable;
use super::python::sdk::definitions::xcom_arg;
use super::python::sdk::exceptions as sdk_exceptions;
use super::python::sdk::execution_time::context as execution_context;
use super::python::sdk::execution_time::xcom as xcom_backend;
use super::python::sdk::io::path as io_path;
use super::python::sdk::lineage;
use super::python::sdk::types as sdk_types;
use super::python::sdk::{definitions::dag, importers};
use super::python::secrets::base_secrets;
use super::python::triggers::base as triggers;
use super::python::utils::state;
use super::python::{
    sdk::{bases::hook, definitions::timetables},
    timetables::base as core_timetable,
};
use pyo3::{prelude::*, types::PyDict};
#[pyfunction]
pub(crate) fn airflow_module_replacements(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    let modules = PyDict::new(py);
    importers::register_group(&modules)?;
    super::python::configuration::register(&modules)?;
    super::python::sdk::configuration::register(&modules)?;
    modules.set_item(base_executor::MODULE_PATH, base_executor::module(py)?)?;
    modules.set_item(base_secrets::MODULE_PATH, base_secrets::module(py)?)?;
    modules.set_item(plugins_manager::MODULE_PATH, plugins_manager::module(py)?)?;
    modules.set_item(policies::MODULE_PATH, policies::module(py)?)?;
    modules.set_item(retry_policy::MODULE_PATH, retry_policy::module(py)?)?;
    modules.set_item(dag::MODULE_PATH, dag::module(py)?)?;
    modules.set_item(deadline::MODULE_PATH, deadline::module(py)?)?;
    modules.set_item(edges::MODULE_PATH, edges::module(py)?)?;
    modules.set_item(context::MODULE_PATH, context::module(py)?)?;
    modules.set_item(
        execution_context::MODULE_PATH,
        execution_context::module(py)?,
    )?;
    modules.set_item(hooks::MODULE_PATH, hooks::module(py)?)?;
    modules.set_item(hook::MODULE_PATH, hook::module(py)?)?;
    modules.set_item(notifier::MODULE_PATH, notifier::module(py)?)?;
    modules.set_item(operatorlink::MODULE_PATH, operatorlink::module(py)?)?;
    modules.set_item(state::MODULE_PATH, state::module(py)?)?;
    modules.set_item(timetable::MODULE_PATH, timetable::module(py)?)?;
    modules.set_item(
        timetables::interval::MODULE_PATH,
        timetables::interval::module(py)?,
    )?;
    modules.set_item(
        timetables::trigger::MODULE_PATH,
        timetables::trigger::module(py)?,
    )?;
    modules.set_item(
        timetables::assets::MODULE_PATH,
        timetables::assets::module(py)?,
    )?;
    modules.set_item(core_timetable::MODULE_PATH, core_timetable::module(py)?)?;
    modules.set_item(wait_policy::MODULE_PATH, wait_policy::module(py)?)?;
    modules.set_item(window::MODULE_PATH, window::module(py)?)?;
    modules.set_item(partition_mapper::MODULE_PATH, partition_mapper::module(py)?)?;
    modules.set_item(identity_mapper::MODULE_PATH, identity_mapper::module(py)?)?;
    modules.set_item(chain_mapper::MODULE_PATH, chain_mapper::module(py)?)?;
    modules.set_item(triggers::MODULE_PATH, triggers::module(py)?)?;
    modules.set_item(connection::MODULE_PATH, connection::module(py)?)?;
    modules.set_item(variable::MODULE_PATH, variable::module(py)?)?;
    modules.set_item(xcom::MODULE_PATH, xcom::module(py)?)?;
    modules.set_item(sdk_types::MODULE_PATH, sdk_types::module(py)?)?;
    modules.set_item(xcom_backend::MODULE_PATH, xcom_backend::module(py)?)?;
    modules.set_item(listener::MODULE_PATH, listener::module(py)?)?;
    modules.set_item(asset::MODULE_PATH, asset::module(py)?)?;
    modules.set_item(
        asset::decorators::MODULE_PATH,
        asset::decorators::module(py)?,
    )?;
    modules.set_item(
        resumablejobmixin::MODULE_PATH,
        resumablejobmixin::module(py)?,
    )?;
    modules.set_item(branch::MODULE_PATH, branch::module(py)?)?;
    modules.set_item(sensor::MODULE_PATH, sensor::module(py)?)?;
    modules.set_item(skipmixin::MODULE_PATH, skipmixin::module(py)?)?;
    modules.set_item(sdk_exceptions::MODULE_PATH, sdk_exceptions::module(py)?)?;
    modules.set_item(core_exceptions::MODULE_PATH, core_exceptions::module(py)?)?;
    modules.set_item(io_path::MODULE_PATH, io_path::module(py)?)?;
    modules.set_item(lineage::MODULE_PATH, lineage::module(py)?)?;
    modules.set_item(lineage::LEGACY_PATH, lineage::legacy_module(py)?)?;
    let params = param::module(py)?;
    modules.set_item(param::MODULE_PATH, &params)?;
    modules.set_item(
        base_auth_manager::MODULE_PATH,
        base_auth_manager::module(py)?,
    )?;
    modules.set_item(xcom_arg::MODULE_PATH, xcom_arg::module(py)?)?;
    modules.set_item(operator::MODULE_PATH, operator::module(py)?)?;
    modules.set_item(mappedoperator::MODULE_PATH, mappedoperator::module(py)?)?;
    modules.set_item(decorator::MODULE_PATH, decorator::module(py)?)?;
    modules.set_item(taskgroup::MODULE_PATH, taskgroup::module(py)?)?;
    decorators::register_legacy(&modules)?;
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
    let spec = py
        .import("importlib.util")?
        .call_method1("find_spec", ("airflow",))?;
    // Provider distributions alone can contribute a namespace package.
    let standalone = spec.is_none() || spec.getattr("loader")?.is_none();
    if standalone {
        param::register_defaults(&params)?;
        modules.set_item("airflow", super::python::package(py)?)?;
        modules.set_item("airflow.sdk", super::python::sdk::package(py)?)?;
    } else {
        // These adapters require the installed provider managers and their child modules.
        super::providers_discovery::register(&modules)?;
    }
    for name in modules.keys() {
        crate::python::validate_registration(name.extract()?, standalone)
            .map_err(pyo3::exceptions::PyImportError::new_err)?;
    }
    Ok(modules)
}
