// Licensed to the Apache Software Foundation (ASF) under one
// or more contributor license agreements.  See the NOTICE file
// distributed with this work for additional information
// regarding copyright ownership.  The ASF licenses this file
// to you under the Apache License, Version 2.0 (the
// "License"); you may not use this file except in compliance
// with the License.  You may obtain a copy of the License at
//
//   http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing,
// software distributed under the License is distributed on an
// "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY
// KIND, either express or implied.  See the License for the
// specific language governing permissions and limitations
// under the License.

mod translations;
mod ui;

use pyo3::exceptions::{PyAttributeError, PyException, PyImportError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyFrozenSet, PyList, PyModule, PySet, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.plugins_manager";
const SHARED: &str = "airflow._shared.plugins_manager";
const MODULE_LOADING: &str = "airflow._shared.module_loading";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

const SHARED_EXPORTS: &[&str] = &[
    "AirflowPluginSource",
    "AppliesToDict",
    "BaseDestinationLiteral",
    "ExternalViewDict",
    "FastAPIAppDict",
    "FastAPIRootMiddlewareDict",
    "PluginActionDestinationLiteral",
    "PluginActionDict",
    "PluginsDirectorySource",
    "ReactAppDict",
    "is_valid_plugin",
];

const CLASS_REGISTRIES: &[(&str, &str)] = &[
    ("get_timetables_plugins", "timetables"),
    ("get_partition_mapper_plugins", "partition_mappers"),
    ("get_windows_plugins", "windows"),
    ("get_deadline_references_plugins", "deadline_references"),
    (
        "get_priority_weight_strategy_plugins",
        "priority_weight_strategies",
    ),
];

#[pyclass(subclass, dict, module = "airflow.plugins_manager")]
struct AirflowPlugin;

#[pymethods]
impl AirflowPlugin {
    #[new]
    fn new() -> Self {
        Self
    }

    #[classmethod]
    fn validate(cls: &Bound<'_, PyType>) -> PyResult<()> {
        if cls.getattr("name")?.is_truthy()? {
            return Ok(());
        }
        let exception = cls.py().import(SHARED)?.getattr("AirflowPluginException")?;
        Err(PyErr::from_value(
            exception.call1(("Your plugin needs a name.",))?,
        ))
    }

    #[classmethod]
    #[pyo3(signature = (*_args, **_kwargs))]
    fn on_load(
        _cls: &Bound<'_, PyType>,
        _args: &Bound<'_, PyTuple>,
        _kwargs: Option<&Bound<'_, PyDict>>,
    ) {
    }
}

#[pyfunction]
#[pyo3(name = "__getattr__", pass_module)]
fn shared_export<'py>(m: &Bound<'py, PyModule>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    if !SHARED_EXPORTS.contains(&name) {
        return Err(PyAttributeError::new_err(format!(
            "module '{MODULE_PATH}' has no attribute '{name}'"
        )));
    }
    // Keep the shared SDK/Core typing and source contracts exactly as defined.
    let value = m.py().import(SHARED)?.getattr(name)?;
    m.setattr(name, &value)?;
    Ok(value)
}

fn logger(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("logging")?
        .call_method1("getLogger", (MODULE_PATH,))
}

fn conf(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("airflow.configuration")?.getattr("conf")
}

fn qualname<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    value
        .py()
        .import(MODULE_LOADING)?
        .call_method1("qualname", (value,))
}

fn source_key<'py>(plugin: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let source = plugin.getattr("source")?;
    if source.is_truthy()? {
        return Ok(source.str()?.into_any());
    }
    let name = plugin.getattr("name")?;
    if name.is_truthy()? {
        Ok(name)
    } else {
        Ok("".into_pyobject(plugin.py())?.into_any())
    }
}

fn load_provider_plugins<'py>(
    providers: &Bound<'py, PyModule>,
    shared: &Bound<'py, PyModule>,
    log: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyList>> {
    let py = providers.py();
    let manager = providers.getattr("ProvidersManager")?.call0()?;
    manager.call_method0("initialize_providers_plugins")?;
    let import_string = py.import(MODULE_LOADING)?.getattr("import_string")?;
    let valid = shared.getattr("is_valid_plugin")?;
    let plugins = PyList::empty(py);
    for provider in manager.getattr("plugins")?.try_iter()? {
        let provider = provider?;
        let plugin_class = provider.getattr("plugin_class")?;
        let loaded = (|| {
            let plugin = import_string.call1((&plugin_class,))?;
            if valid.call1((&plugin,))?.is_truthy()? {
                plugins.append(plugin)?;
            } else {
                log.call_method1(
                    "warning",
                    ("Plugin %s is not a valid plugin", provider.getattr("name")?),
                )?;
            }
            Ok::<_, PyErr>(())
        })();
        if let Err(error) = loaded {
            if !error.is_instance_of::<PyImportError>(py) {
                return Err(error);
            }
            log_error(
                log,
                "Failed to load provider plugin %s",
                &plugin_class,
                &error,
            )?;
        }
    }
    Ok(plugins)
}

fn log_error(
    log: &Bound<'_, PyAny>,
    message: &str,
    subject: &Bound<'_, PyAny>,
    error: &PyErr,
) -> PyResult<()> {
    let kwargs = PyDict::new(log.py());
    kwargs.set_item("exc_info", error.value(log.py()))?;
    log.call_method("error", (message, subject), Some(&kwargs))?;
    Ok(())
}

fn register_plugins(
    discovered: &Bound<'_, PyAny>,
    discovered_errors: &Bound<'_, PyDict>,
    plugins: &Bound<'_, PyList>,
    errors: &Bound<'_, PyDict>,
    names: &Bound<'_, PySet>,
    log: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let py = plugins.py();
    for plugin in discovered.try_iter()? {
        let plugin = plugin?;
        let name = plugin.getattr("name")?;
        if names.contains(&name)? {
            let message = format!("Plugin {} already registered, skipping", name.repr()?);
            log.call_method1("warning", (&message,))?;
            errors.set_item(source_key(&plugin)?, message)?;
            continue;
        }
        names.add(&name)?;
        match plugin.call_method0("on_load") {
            Ok(_) => plugins.append(&plugin)?,
            Err(error) if error.is_instance_of::<PyException>(py) => {
                log_error(log, "Failed to load plugin %s", &name, &error)?;
                errors.set_item(source_key(&plugin)?, error.value(py).str()?)?;
            }
            Err(error) => return Err(error),
        }
    }
    errors.update(discovered_errors.as_mapping())
}

#[pyfunction]
fn _get_plugins(py: Python<'_>) -> PyResult<(Bound<'_, PyList>, Bound<'_, PyDict>)> {
    let settings = py.import("airflow.settings")?;
    let folder = settings.getattr("PLUGINS_FOLDER")?;
    if !folder.is_truthy()? {
        return Err(PyValueError::new_err("Plugins folder is not set"));
    }

    let log = logger(py)?;
    let providers = py.import("airflow.providers_manager")?;
    let shared = py.import(SHARED)?;
    let config = conf(py)?;
    let plugins = PyList::empty(py);
    let errors = PyDict::new(py);
    let names = PySet::empty(py)?;

    let timer = py
        .import("airflow._shared.observability.metrics.stats")?
        .call_method0("timer")?;
    timer.call_method0("start")?;
    let loaded = (|| {
        let examples = config
            .call_method1("getboolean", ("core", "LOAD_EXAMPLES"))?
            .is_truthy()?;
        let fallback = PyDict::new(py);
        fallback.set_item("fallback", "glob")?;
        let syntax = config.call_method(
            "get_mandatory_value",
            ("core", "DAG_IGNORE_FILE_SYNTAX"),
            Some(&fallback),
        )?;
        let example_module = examples.then_some("airflow.example_dags.plugins");
        let directory = shared.call_method1(
            "_load_plugins_from_plugin_directory",
            (folder, examples, example_module, syntax),
        )?;
        let directory = directory.cast::<PyTuple>()?;
        register_plugins(
            &directory.get_item(0)?,
            directory.get_item(1)?.cast()?,
            &plugins,
            &errors,
            &names,
            &log,
        )?;

        let entrypoints = shared.call_method1(
            "_load_entrypoint_plugins",
            (providers.getattr("provider_incompatibility_reason")?,),
        )?;
        let entrypoints = entrypoints.cast::<PyTuple>()?;
        register_plugins(
            &entrypoints.get_item(0)?,
            entrypoints.get_item(1)?.cast()?,
            &plugins,
            &errors,
            &names,
            &log,
        )?;

        if !settings.getattr("LAZY_LOAD_PROVIDERS")?.is_truthy()? {
            let discovered = load_provider_plugins(&providers, &shared, &log)?;
            register_plugins(
                discovered.as_any(),
                &PyDict::new(py),
                &plugins,
                &errors,
                &names,
                &log,
            )?;
        }
        Ok::<_, PyErr>(())
    })();
    timer.call_method0("stop")?;
    loaded?;

    if !errors.is_empty() {
        let sorted = py
            .import("builtins")?
            .call_method1("sorted", (errors.keys(),))?;
        log.call_method1(
            "warning",
            ("Failed to load %d plugin file(s): %s", errors.len(), sorted),
        )?;
    } else if plugins.is_empty() {
        log.call_method1(
            "debug",
            ("No plugins loaded (plugins folder is empty or contains no valid plugins)",),
        )?;
    } else {
        log.call_method1(
            "debug",
            (
                "Loading %d plugin(s) took %.2f ms",
                plugins.len(),
                timer.getattr("duration")?,
            ),
        )?;
    }
    Ok((plugins, errors))
}

fn loaded_plugins<'py>(m: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyList>> {
    Ok(m.call_method0("_get_plugins")?.get_item(0)?.cast_into()?)
}

#[pyfunction(pass_module)]
fn ensure_plugins_loaded(m: &Bound<'_, PyModule>) -> PyResult<()> {
    loaded_plugins(m)?;
    Ok(())
}

#[pyfunction(pass_module)]
fn get_import_errors<'py>(m: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyAny>> {
    m.call_method0("_get_plugins")?.get_item(1)
}

#[pyfunction(pass_module)]
fn validate_plugin_teams(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    if !conf(py)?
        .call_method1("getboolean", ("core", "multi_team"))?
        .is_truthy()?
    {
        return Ok(());
    }
    let plugins = loaded_plugins(m)?;
    let errors = get_import_errors(m)?;
    let teams = py
        .import("airflow.models.team")?
        .getattr("Team")?
        .call_method0("get_all_team_names")?;
    let log = logger(py)?;
    for plugin in plugins.iter() {
        let team = plugin.getattr("team_name")?;
        if team.is_none() || teams.contains(&team)? {
            continue;
        }
        let name = plugin.getattr("name")?;
        let message = format!(
            "Plugin '{name}' is assigned to team '{team}', which does not exist. Create a team with `airflow teams create <team_name>`, or update the plugin to use an existing team."
        );
        log.call_method1("warning", (&message,))?;
        errors.set_item(source_key(&plugin)?, message)?;
    }
    Ok(())
}

fn collect<'py>(m: &Bound<'py, PyModule>, field: &str) -> PyResult<Bound<'py, PyList>> {
    let result = PyList::empty(m.py());
    for plugin in loaded_plugins(m)?.iter() {
        result.call_method1("extend", (plugin.getattr(field)?,))?;
    }
    Ok(result)
}

#[pyfunction(pass_module)]
fn get_global_operator_extra_links<'py>(m: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyList>> {
    collect(m, "global_operator_extra_links")
}

#[pyfunction(pass_module)]
fn get_operator_extra_links<'py>(m: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyList>> {
    collect(m, "operator_extra_links")
}

fn add_team(
    teams: &Bound<'_, PyDict>,
    key: &Bound<'_, PyAny>,
    team: &Bound<'_, PyAny>,
) -> PyResult<()> {
    if let Some(members) = teams.get_item(key)? {
        members.cast::<PySet>()?.add(team)?;
    } else {
        teams.set_item(key, PySet::new(teams.py(), [team])?)?;
    }
    Ok(())
}

#[pyfunction(pass_module)]
fn _get_extra_link_class_teams<'py>(m: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyDict>> {
    let teams = PyDict::new(m.py());
    for plugin in loaded_plugins(m)?.iter() {
        let team = plugin.getattr("team_name")?;
        for field in ["global_operator_extra_links", "operator_extra_links"] {
            for link in plugin.getattr(field)?.try_iter()? {
                add_team(&teams, link?.get_type().as_any(), &team)?;
            }
        }
    }
    Ok(teams)
}

#[pyfunction(pass_module)]
fn is_extra_link_visible_to_team(
    m: &Bound<'_, PyModule>,
    link: &Bound<'_, PyAny>,
    team_name: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    let teams = m.call_method0("_get_extra_link_class_teams")?;
    match teams.cast::<PyDict>()?.get_item(link.get_type())? {
        Some(registered) => {
            Ok(registered.contains(m.py().None())? || registered.contains(team_name)?)
        }
        None => Ok(true),
    }
}

#[pyfunction(pass_module)]
fn get_scheduling_class_teams<'py>(m: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyDict>> {
    let py = m.py();
    let helpers = py.import("airflow.serialization.helpers")?;
    let teams = PyDict::new(py);
    for plugin in loaded_plugins(m)?.iter() {
        let team = plugin.getattr("team_name")?;
        for &(_, field) in CLASS_REGISTRIES {
            for entry in plugin.getattr(field)?.try_iter()? {
                let name = qualname(&entry?)?;
                if helpers
                    .call_method1("is_core_timetable_import_path", (&name,))?
                    .is_truthy()?
                    || helpers
                        .call_method1("is_core_partition_mapper_import_path", (&name,))?
                        .is_truthy()?
                {
                    continue;
                }
                add_team(&teams, &name, &team)?;
            }
        }
    }

    let result = PyDict::new(py);
    for (name, members) in teams.iter() {
        result.set_item(name, PyFrozenSet::new(py, members.cast::<PySet>()?.iter())?)?;
    }
    Ok(result)
}

#[pyfunction(pass_module)]
fn integrate_macros_plugins(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let path = "airflow.sdk.execution_time.macros";
    py.import(SHARED)?.call_method1(
        "integrate_macros_plugins",
        (py.import(path)?, path, loaded_plugins(m)?),
    )?;
    Ok(())
}

#[pyfunction(pass_module)]
fn integrate_listener_plugins(
    m: &Bound<'_, PyModule>,
    listener_manager: &Bound<'_, PyAny>,
) -> PyResult<()> {
    m.py().import(SHARED)?.call_method1(
        "integrate_listener_plugins",
        (listener_manager, loaded_plugins(m)?),
    )?;
    Ok(())
}

#[pyfunction(pass_module)]
fn get_flask_plugins<'py>(
    m: &Bound<'py, PyModule>,
) -> PyResult<(Bound<'py, PyList>, Bound<'py, PyList>, Bound<'py, PyList>)> {
    let py = m.py();
    let blueprints = PyList::empty(py);
    let views = PyList::empty(py);
    let links = PyList::empty(py);
    let log = logger(py)?;
    for plugin in loaded_plugins(m)?.iter() {
        let name = plugin.getattr("name")?;
        let plugin_views = plugin.getattr("appbuilder_views")?;
        let plugin_links = plugin.getattr("appbuilder_menu_items")?;
        views.call_method1("extend", (&plugin_views,))?;
        links.call_method1("extend", (&plugin_links,))?;
        for blueprint in plugin.getattr("flask_blueprints")?.try_iter()? {
            let entry = PyDict::new(py);
            entry.set_item("name", &name)?;
            entry.set_item("blueprint", blueprint?)?;
            blueprints.append(entry)?;
        }

        if (plugin.getattr("admin_views")?.is_truthy()? && !plugin_views.is_truthy()?)
            || (plugin.getattr("menu_links")?.is_truthy()? && !plugin_links.is_truthy()?)
        {
            log.call_method1("warning", (
                "Plugin '%s' may not be compatible with the current Airflow version. Please contact the author of the plugin.",
                name,
            ))?;
        }
    }
    Ok((blueprints, views, links))
}

fn copy_dict<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    Ok(value
        .py()
        .get_type::<PyDict>()
        .call1((value,))?
        .cast_into()?)
}

#[pyfunction(pass_module)]
fn get_fastapi_plugins<'py>(
    m: &Bound<'py, PyModule>,
) -> PyResult<(Bound<'py, PyList>, Bound<'py, PyList>)> {
    validate_plugin_teams(m)?;
    let apps = PyList::empty(m.py());
    let middlewares = PyList::empty(m.py());
    for plugin in loaded_plugins(m)?.iter() {
        let team = plugin.getattr("team_name")?;
        for (field, target) in [
            ("fastapi_apps", &apps),
            ("fastapi_root_middlewares", &middlewares),
        ] {
            for entry in plugin.getattr(field)?.try_iter()? {
                let copy = copy_dict(&entry?)?;
                copy.set_item("team_name", &team)?;
                target.append(copy)?;
            }
        }
    }
    Ok((apps, middlewares))
}

const INFO_FIELDS: &[&str] = &[
    "macros",
    "admin_views",
    "flask_blueprints",
    "fastapi_apps",
    "fastapi_root_middlewares",
    "external_views",
    "react_apps",
    "ui_actions",
    "menu_links",
    "appbuilder_views",
    "appbuilder_menu_items",
    "global_operator_extra_links",
    "operator_extra_links",
    "source",
    "timetables",
    "listeners",
    "priority_weight_strategies",
];

fn render_info_field<'py>(plugin: &Bound<'py, PyAny>, field: &str) -> PyResult<Bound<'py, PyAny>> {
    let py = plugin.py();
    let value = plugin.getattr(field)?;
    if !matches!(
        field,
        "global_operator_extra_links"
            | "operator_extra_links"
            | "macros"
            | "timetables"
            | "priority_weight_strategies"
            | "listeners"
            | "appbuilder_views"
            | "flask_blueprints"
            | "fastapi_apps"
            | "fastapi_root_middlewares"
    ) {
        return Ok(value);
    }

    let result = PyList::empty(py);
    for entry in value.try_iter()? {
        let entry = entry?;
        match field {
            "global_operator_extra_links" | "operator_extra_links" => {
                result.append(format!("<{} object>", qualname(entry.get_type().as_any())?))?;
            }
            "macros" | "timetables" | "priority_weight_strategies" => {
                result.append(qualname(&entry)?)?
            }
            "listeners" if entry.is_instance_of::<PyModule>() => {
                result.append(entry.getattr("__name__")?)?
            }
            "listeners" => result.append(qualname(&entry)?)?,
            "appbuilder_views" | "fastapi_apps" => {
                let key = if field == "appbuilder_views" {
                    "view"
                } else {
                    "app"
                };
                let copy = copy_dict(&entry)?;
                let name = copy
                    .get_item(key)?
                    .map(|value| qualname(value.get_type().as_any()))
                    .transpose()?;
                copy.set_item(key, name)?;
                result.append(copy)?;
            }
            "flask_blueprints" => result.append(format!(
                "<{}: name={} import_name={}>",
                qualname(entry.get_type().as_any())?,
                entry.getattr("name")?.repr()?,
                entry.getattr("import_name")?.repr()?,
            ))?,
            "fastapi_root_middlewares" => {
                let copy = copy_dict(&entry)?;
                for key in ["args", "kwargs"] {
                    if copy.contains(key)? {
                        copy.del_item(key)?;
                    }
                }
                if let Some(middleware) = copy.get_item("middleware")? {
                    copy.set_item("middleware", qualname(&middleware)?)?;
                }
                result.append(copy)?;
            }
            _ => unreachable!(),
        }
    }
    Ok(result.into_any())
}

#[pyfunction(pass_module, signature = (attrs_to_dump=None))]
fn get_plugin_info<'py>(
    m: &Bound<'py, PyModule>,
    attrs_to_dump: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyList>> {
    let py = m.py();
    for initializer in [
        "get_flask_plugins",
        "get_fastapi_plugins",
        "get_global_operator_extra_links",
        "get_operator_extra_links",
        "_get_ui_plugins",
    ] {
        m.call_method0(initializer)?;
    }

    let default_fields = PyTuple::new(py, INFO_FIELDS.iter().copied())?;
    let attrs = match attrs_to_dump {
        Some(attrs) if attrs.is_truthy()? => attrs,
        _ => default_fields.as_any(),
    };
    let result = PyList::empty(py);
    for plugin in loaded_plugins(m)?.iter() {
        let info = PyDict::new(py);
        for field in ["name", "team_name"] {
            info.set_item(field, plugin.getattr(field)?)?;
        }
        for field in attrs.try_iter()? {
            let field = field?.extract::<String>()?;
            info.set_item(&field, render_info_field(&plugin, &field)?)?;
        }
        result.append(info)?;
    }
    Ok(result)
}

fn cache_function(m: &Bound<'_, PyModule>, name: &str) -> PyResult<()> {
    let cache = m.py().import("functools")?.getattr("cache")?;
    m.setattr(name, cache.call1((m.getattr(name)?,))?)
}

macro_rules! registry_function {
    ($name:ident, $field:literal) => {
        #[pyfunction(pass_module)]
        fn $name<'py>(m: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyDict>> {
            let registry = PyDict::new(m.py());
            for entry in collect(m, $field)?.iter() {
                registry.set_item(qualname(&entry)?, entry)?;
            }
            Ok(registry)
        }
    };
}

registry_function!(get_timetables_plugins, "timetables");
registry_function!(get_partition_mapper_plugins, "partition_mappers");
registry_function!(get_windows_plugins, "windows");
registry_function!(get_deadline_references_plugins, "deadline_references");
registry_function!(
    get_priority_weight_strategy_plugins,
    "priority_weight_strategies"
);

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    m.setattr(
        "__doc__",
        "Discover Airflow plugins and expose their extensions.",
    )?;
    m.add_class::<AirflowPlugin>()?;
    let plugin = m.getattr("AirflowPlugin")?;
    for field in ["name", "source", "team_name"] {
        plugin.setattr(field, py.None())?;
    }
    for field in [
        "macros",
        "admin_views",
        "flask_blueprints",
        "fastapi_apps",
        "fastapi_root_middlewares",
        "external_views",
        "react_apps",
        "ui_actions",
        "ui_translations",
        "menu_links",
        "appbuilder_views",
        "appbuilder_menu_items",
        "global_operator_extra_links",
        "operator_extra_links",
        "timetables",
        "partition_mappers",
        "windows",
        "deadline_references",
        "listeners",
        "hook_lineage_readers",
        "priority_weight_strategies",
    ] {
        plugin.setattr(field, PyList::empty(py))?;
    }
    m.add_function(wrap_pyfunction!(shared_export, &m)?)?;
    m.add_function(wrap_pyfunction!(_get_plugins, &m)?)?;
    m.add_function(wrap_pyfunction!(ensure_plugins_loaded, &m)?)?;
    m.add_function(wrap_pyfunction!(get_import_errors, &m)?)?;
    m.add_function(wrap_pyfunction!(validate_plugin_teams, &m)?)?;
    m.add_function(wrap_pyfunction!(get_global_operator_extra_links, &m)?)?;
    m.add_function(wrap_pyfunction!(get_operator_extra_links, &m)?)?;
    m.add_function(wrap_pyfunction!(_get_extra_link_class_teams, &m)?)?;
    m.add_function(wrap_pyfunction!(is_extra_link_visible_to_team, &m)?)?;
    m.add_function(wrap_pyfunction!(get_scheduling_class_teams, &m)?)?;
    m.add_function(wrap_pyfunction!(integrate_macros_plugins, &m)?)?;
    m.add_function(wrap_pyfunction!(integrate_listener_plugins, &m)?)?;
    m.add_function(wrap_pyfunction!(get_flask_plugins, &m)?)?;
    m.add_function(wrap_pyfunction!(get_fastapi_plugins, &m)?)?;
    m.add_function(wrap_pyfunction!(get_plugin_info, &m)?)?;
    m.add_function(wrap_pyfunction!(get_timetables_plugins, &m)?)?;
    m.add_function(wrap_pyfunction!(get_partition_mapper_plugins, &m)?)?;
    m.add_function(wrap_pyfunction!(get_windows_plugins, &m)?)?;
    m.add_function(wrap_pyfunction!(get_deadline_references_plugins, &m)?)?;
    m.add_function(wrap_pyfunction!(get_priority_weight_strategy_plugins, &m)?)?;
    translations::install(&m)?;
    ui::install(&m)?;

    for name in [
        "_get_plugins",
        "_get_extra_link_class_teams",
        "get_global_operator_extra_links",
        "get_operator_extra_links",
        "get_scheduling_class_teams",
        "integrate_macros_plugins",
        "get_flask_plugins",
        "get_fastapi_plugins",
    ]
    .into_iter()
    .chain(CLASS_REGISTRIES.iter().map(|&(name, _)| name))
    {
        cache_function(&m, name)?;
    }
    let exports = PyList::new(py, SHARED_EXPORTS.iter().copied())?;
    for name in m.dict().keys().iter() {
        if !name.extract::<String>()?.starts_with('_') {
            exports.append(name)?;
        }
    }
    m.add("__all__", exports)?;
    Ok(m)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || create_module(py).map(Bound::unbind))?
        .bind(py)
        .clone())
}
