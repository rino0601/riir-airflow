mod catalog;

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
use super::python::sdk::definitions::callback;
use super::python::sdk::definitions::connection;
use super::python::sdk::definitions::context;
use super::python::sdk::definitions::deadline;
use super::python::sdk::definitions::decorators;
use super::python::sdk::definitions::edges;
use super::python::sdk::definitions::r#loop as loop_definition;
use super::python::sdk::definitions::mappedoperator;
use super::python::sdk::definitions::param;
use super::python::sdk::definitions::partition_mappers;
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
use pyo3::{exceptions::PyImportError, prelude::*, types::PyDict};

#[pyfunction]
pub(crate) fn airflow_module_replacements(
    py: Python<'_>,
) -> PyResult<(Bound<'_, PyDict>, Vec<&'static str>)> {
    let modules = PyDict::new(py);
    let standalone;
    macro_rules! register {
        (detect) => {
            let spec = py
                .import("importlib.util")?
                .call_method1("find_spec", ("airflow",))?;
            // Provider distributions alone can contribute a namespace package.
            standalone = spec.is_none() || spec.getattr("loader")?.is_none();
            if standalone {
                modules
                    .get_item(core_timetable::MODULE_PATH)?
                    .ok_or_else(|| PyImportError::new_err("Missing timetable module"))?
                    .setattr(
                        "_riir_exec_module",
                        wrap_pyfunction!(core_timetable::standalone, py)?,
                    )?;
                let params = modules
                    .get_item(param::MODULE_PATH)?
                    .ok_or_else(|| PyImportError::new_err("Missing parameter module"))?;
                params.setattr(
                    "_riir_exec_module",
                    wrap_pyfunction!(param::standalone, py)?,
                )?;
            }
        };
        ($factory:path => $group:tt) => {
            $factory(&modules)?;
        };
        ($factory:path, $name:literal => $requires:expr, $upstream:expr) => {
            modules.set_item($name, $factory(py)?)?;
        };
    }
    catalog::catalog!(register, standalone);
    let declarations = catalog::declarations(standalone);
    let plan = crate::module_init::plan(&declarations).map_err(PyImportError::new_err)?;
    for name in &plan.order {
        crate::python::validate_registration(name, standalone).map_err(PyImportError::new_err)?;
        let module = modules
            .get_item(name)?
            .ok_or_else(|| PyImportError::new_err(format!("Missing registration: {name}")))?;
        if module.cast::<PyModule>()?.name()? != *name {
            return Err(PyImportError::new_err(format!(
                "Mismatched registration: {name}"
            )));
        }
    }
    if modules.len() != plan.order.len() {
        return Err(PyImportError::new_err("Undeclared Airflow registration"));
    }
    let ready = plan
        .order
        .into_iter()
        .filter(|name| !plan.blocked.contains_key(name))
        .collect();
    Ok((modules, ready))
}
