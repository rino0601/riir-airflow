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
    let loaded_modules = py.import("sys")?.getattr("modules")?;
    // A preloaded DAG registers with the installed importer and decorator scopes.
    let native_dag = !loaded_modules.contains(dag::MODULE_PATH)?;
    if native_dag {
        importers::register_group(&modules, &loaded_modules)?;
    }
    super::python::configuration::register(&modules, &loaded_modules)?;
    super::python::sdk::configuration::register(&modules, &loaded_modules)?;
    super::providers_discovery::register(&modules, &loaded_modules)?;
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
    if native_dag {
        modules.set_item(dag::MODULE_PATH, dag::module(py)?)?;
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
    if !loaded_modules.contains(hook::MODULE_PATH)? {
        modules.set_item(hook::MODULE_PATH, hook::module(py)?)?;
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
    if !loaded_modules.contains(timetables::interval::MODULE_PATH)? {
        modules.set_item(
            timetables::interval::MODULE_PATH,
            timetables::interval::module(py)?,
        )?;
    }
    // Preserve SDK trigger identities if the DAG or timetable encoder has loaded them.
    if !loaded_modules.contains(timetables::trigger::MODULE_PATH)? {
        modules.set_item(
            timetables::trigger::MODULE_PATH,
            timetables::trigger::module(py)?,
        )?;
    }
    // Keep SDK timetable identities already registered with the serializer.
    if !loaded_modules.contains(timetables::assets::MODULE_PATH)? {
        modules.set_item(
            timetables::assets::MODULE_PATH,
            timetables::assets::module(py)?,
        )?;
    }
    modules.set_item(core_timetable::MODULE_PATH, core_timetable::module(py)?)?;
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
    if !loaded_modules.contains(lineage::LEGACY_PATH)? {
        modules.set_item(lineage::LEGACY_PATH, lineage::legacy_module(py)?)?;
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
    // Operators collect work in the scope opened by XComArg or ContextWrapper.
    // Keep one implementation across these types when providers captured SDK classes.
    let native_scopes = !loaded_modules.contains(operator::MODULE_PATH)?
        && !loaded_modules.contains(mappedoperator::MODULE_PATH)?
        && !loaded_modules.contains(xcom_arg::MODULE_PATH)?
        && !loaded_modules.contains(decorators::MODULE_PATH)?;
    if native_scopes {
        modules.set_item(xcom_arg::MODULE_PATH, xcom_arg::module(py)?)?;
        modules.set_item(operator::MODULE_PATH, operator::module(py)?)?;
        modules.set_item(mappedoperator::MODULE_PATH, mappedoperator::module(py)?)?;
    }
    if native_dag && !loaded_modules.contains(decorator::MODULE_PATH)? {
        modules.set_item(decorator::MODULE_PATH, decorator::module(py)?)?;
    }
    // Keep any group classes already captured by DAGs and provider factories.
    if !loaded_modules.contains(taskgroup::MODULE_PATH)? {
        modules.set_item(taskgroup::MODULE_PATH, taskgroup::module(py)?)?;
    }
    decorators::register_legacy(&modules)?;
    if !loaded_modules.contains(decorators::MODULE_PATH)? {
        modules.set_item(
            decorators::condition::MODULE_PATH,
            decorators::condition::module(py)?,
        )?;
        if native_scopes {
            modules.set_item(
                decorators::setup_teardown::MODULE_PATH,
                decorators::setup_teardown::module(py)?,
            )?;
        }
        modules.set_item(
            decorators::task_group::MODULE_PATH,
            decorators::task_group::module(py)?,
        )?;
        modules.set_item(decorators::MODULE_PATH, decorators::module(py)?)?;
    }
    if !loaded_modules.contains("airflow")? {
        let spec = py
            .import("importlib.util")?
            .call_method1("find_spec", ("airflow",))?;
        // Provider distributions alone can contribute a namespace package.
        if spec.is_none() || spec.getattr("loader")?.is_none() {
            if let Some(params) = modules.get_item(param::MODULE_PATH)? {
                param::register_defaults(params.cast::<PyModule>()?)?;
            }
            modules.set_item("airflow", super::python::package(py)?)?;
            modules.set_item("airflow.sdk", super::python::sdk::package(py)?)?;
        }
    }
    Ok(modules)
}
