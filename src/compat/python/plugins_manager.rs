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

use crate::compat::objects::qualname;
use pyo3::exceptions::{PyAttributeError, PyException, PyOSError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyAny, PyDict, PyFrozenSet, PyList, PyModule, PySet, PyString, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.plugins_manager";
const SHARED: &str = "airflow._shared.plugins_manager";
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
    shared: &Bound<'py, PyModule>,
    log: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyList>> {
    let py = shared.py();
    let plugins = PyList::empty(py);
    let Some(registry) = crate::compat::provider_runtime::core_registry(py)? else {
        return Ok(plugins);
    };
    let loader = crate::compat::objects::loader(py)?;
    let valid = shared.getattr("is_valid_plugin")?;
    for (path, name, _) in &registry.plugins {
        let plugin = match loader.call_method1("import_string", (path,)) {
            Ok(plugin) if plugin.is_truthy()? => plugin,
            Ok(_) => continue,
            Err(error) if error.is_instance_of::<PyException>(py) => {
                log_error(
                    log,
                    "Failed to load provider plugin %s",
                    PyString::new(py, path).as_any(),
                    &error,
                )?;
                continue;
            }
            Err(error) => return Err(error),
        };
        if valid.call1((&plugin,))?.is_truthy()? {
            plugins.append(plugin)?;
        } else {
            log.call_method1("warning", ("Plugin %s is not a valid plugin", name))?;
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

fn collect_plugin(plugin: &Bound<'_, PyAny>, discovered: &Bound<'_, PyList>) -> PyResult<()> {
    let py = plugin.py();
    if let Ok(class) = plugin.cast::<PyType>()
        && class.is_subclass_of::<AirflowPlugin>()?
        && !class.is(&py.get_type::<AirflowPlugin>())
    {
        class.call_method0("validate")?;
        discovered.append(class.call0()?)?;
    }
    Ok(())
}

fn directory_plugins<'py>(
    py: Python<'py>,
    discovered: &Bound<'py, PyList>,
    failures: &Bound<'py, PyDict>,
    log: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let folder: std::path::PathBuf = super::configuration::plugins_folder(py)?.extract()?;
    if !folder.is_dir() {
        return Ok(());
    }
    let regexp = super::configuration::ignore_syntax(py)?.eq("regexp")?;
    let util = py.import("importlib.util")?;
    let modules = py.import("sys")?.getattr("modules")?;
    for path in crate::compat::discovery::files(py, &folder, regexp)? {
        if path.extension().is_none_or(|ext| ext != "py") || !path.is_file() {
            continue;
        }
        let Some(name) = path.file_stem() else {
            continue;
        };
        let load = || -> PyResult<()> {
            let spec = util.call_method1("spec_from_file_location", (name, &path))?;
            let module = util.call_method1("module_from_spec", (&spec,))?;
            modules.set_item(name, &module)?;
            spec.getattr("loader")?
                .call_method1("exec_module", (&module,))?;
            for value in module.cast::<PyModule>()?.dict().values().iter() {
                collect_plugin(&value, discovered)?;
            }
            Ok(())
        };
        match load() {
            Err(error) if error.is_instance_of::<PyException>(py) => {
                let file = path.as_os_str().into_pyobject(py)?;
                log_error(log, "Failed to import plugin %s", file.as_any(), &error)?;
                failures.set_item(file, error.value(py).str()?)?;
            }
            result => result?,
        }
    }
    Ok(())
}

// Standalone compat has no Core settings or shared plugin loader.
fn installed_plugins(py: Python<'_>) -> PyResult<(Bound<'_, PyList>, Bound<'_, PyDict>)> {
    let log = logger(py)?;
    let filter = PyDict::new(py);
    filter.set_item("group", "airflow.plugins")?;
    let entries =
        py.import("importlib.metadata")?
            .call_method("entry_points", (), Some(&filter))?;
    let discovered = PyList::empty(py);
    let failures = PyDict::new(py);
    directory_plugins(py, &discovered, &failures, &log)?;
    for entry in entries.try_iter()? {
        let entry = entry?;
        let module = entry.getattr("module")?;
        if let Some(reason) =
            crate::compat::providers_discovery::incompatibility_reason(&entry.getattr("dist")?)?
        {
            failures.set_item(module, reason)?;
            continue;
        }
        let load = || -> PyResult<()> {
            let plugin = entry.call_method0("load")?;
            collect_plugin(&plugin, &discovered)
        };
        match load() {
            Err(error) if error.is_instance_of::<PyException>(py) => {
                log_error(&log, "Failed to import plugin %s", &module, &error)?;
                failures.set_item(module, error.value(py).str()?)?;
            }
            result => result?,
        }
    }
    let plugins = PyList::empty(py);
    let errors = PyDict::new(py);
    register_plugins(
        &discovered,
        &failures,
        &plugins,
        &errors,
        &PySet::empty(py)?,
        &log,
    )?;
    Ok((plugins, errors))
}

#[pyfunction]
fn _get_plugins(py: Python<'_>) -> PyResult<(Bound<'_, PyList>, Bound<'_, PyDict>)> {
    let settings = match py.import("airflow.settings") {
        Ok(settings) => settings,
        Err(error)
            if error.is_instance_of::<pyo3::exceptions::PyModuleNotFoundError>(py)
                && error.value(py).getattr("name")?.eq("airflow.settings")? =>
        {
            return installed_plugins(py);
        }
        Err(error) => return Err(error),
    };
    let folder = settings.getattr("PLUGINS_FOLDER")?;
    if !folder.is_truthy()? {
        return Err(PyValueError::new_err("Plugins folder is not set"));
    }

    let log = logger(py)?;
    let shared = py.import(SHARED)?;
    let plugins = PyList::empty(py);
    let errors = PyDict::new(py);
    let names = PySet::empty(py)?;

    let timer = py
        .import("airflow._shared.observability.metrics.stats")?
        .call_method0("timer")?;
    timer.call_method0("start")?;
    let loaded = (|| {
        let examples = super::configuration::load_examples(py)?;
        let syntax = super::configuration::ignore_syntax(py)?;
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
            (wrap_pyfunction!(
                crate::compat::providers_discovery::incompatibility_reason,
                py
            )?,),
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
            let discovered = load_provider_plugins(&shared, &log)?;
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
    if !crate::compat::python::configuration::multi_team(py)? {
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
    let teams = PyDict::new(py);
    for plugin in loaded_plugins(m)?.iter() {
        let team = plugin.getattr("team_name")?;
        for &(_, field) in CLASS_REGISTRIES {
            for entry in plugin.getattr(field)?.try_iter()? {
                let name = qualname(&entry?)?;
                if crate::scheduler::is_core_scheduling_class(name.extract()?) {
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
    for plugin in loaded_plugins(m)?.iter() {
        if plugin.getattr("name")?.is_none() {
            plugin.call_method0("validate")?;
        }
        for listener in plugin.getattr("listeners")?.try_iter()? {
            listener_manager.call_method1("add_listener", (listener?,))?;
        }
    }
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
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
    Ok(m)
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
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
    m.add_function(wrap_pyfunction!(shared_export, m)?)?;
    m.add_function(wrap_pyfunction!(_get_plugins, m)?)?;
    m.add_function(wrap_pyfunction!(ensure_plugins_loaded, m)?)?;
    m.add_function(wrap_pyfunction!(get_import_errors, m)?)?;
    m.add_function(wrap_pyfunction!(validate_plugin_teams, m)?)?;
    m.add_function(wrap_pyfunction!(get_global_operator_extra_links, m)?)?;
    m.add_function(wrap_pyfunction!(get_operator_extra_links, m)?)?;
    m.add_function(wrap_pyfunction!(_get_extra_link_class_teams, m)?)?;
    m.add_function(wrap_pyfunction!(is_extra_link_visible_to_team, m)?)?;
    m.add_function(wrap_pyfunction!(get_scheduling_class_teams, m)?)?;
    m.add_function(wrap_pyfunction!(integrate_macros_plugins, m)?)?;
    m.add_function(wrap_pyfunction!(integrate_listener_plugins, m)?)?;
    m.add_function(wrap_pyfunction!(get_flask_plugins, m)?)?;
    m.add_function(wrap_pyfunction!(get_fastapi_plugins, m)?)?;
    m.add_function(wrap_pyfunction!(get_plugin_info, m)?)?;
    m.add_function(wrap_pyfunction!(get_timetables_plugins, m)?)?;
    m.add_function(wrap_pyfunction!(get_partition_mapper_plugins, m)?)?;
    m.add_function(wrap_pyfunction!(get_windows_plugins, m)?)?;
    m.add_function(wrap_pyfunction!(get_deadline_references_plugins, m)?)?;
    m.add_function(wrap_pyfunction!(get_priority_weight_strategy_plugins, m)?)?;
    install_translations(m)?;
    install_ui(m)?;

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
        cache_function(m, name)?;
    }
    let exports = PyList::new(py, SHARED_EXPORTS.iter().copied())?;
    for name in m.dict().keys().iter() {
        if !name.extract::<String>()?.starts_with('_') {
            exports.append(name)?;
        }
    }
    m.add("__all__", exports)?;
    Ok(())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || create_module(py).map(Bound::unbind))?
        .bind(py)
        .clone())
}

#[pyfunction]
fn merge_translations<'py>(
    base: &Bound<'py, PyAny>,
    r#override: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyDict>> {
    let merged = copy_dict(base)?;
    for (key, value) in r#override.iter() {
        let entry = match (merged.get_item(&key)?, value.cast::<PyDict>()) {
            (Some(existing), Ok(nested)) if existing.is_instance_of::<PyDict>() => {
                merge_translations(&existing, nested)?.into_any()
            }
            _ => value,
        };
        merged.set_item(key, entry)?;
    }
    Ok(merged)
}

fn namespace_map<'py>(
    translations: &Bound<'py, PyDict>,
    language: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    if let Some(map) = translations.get_item(language)? {
        return Ok(map.cast_into()?);
    }
    let map = PyDict::new(translations.py());
    translations.set_item(language, &map)?;
    Ok(map)
}

fn read_json<'py>(path: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let text = path.call_method1("read_text", ("utf-8",))?;
    path.py().import("json")?.call_method1("loads", (text,))
}

fn load_source<'py>(
    source: &Bound<'py, PyAny>,
    log: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    let py = source.py();
    let translations = PyDict::new(py);
    if let Ok(mapping) = source.cast::<PyDict>() {
        for (language, namespaces) in mapping.iter() {
            for entry in namespaces.call_method0("items")?.try_iter()? {
                let (namespace, keys) = entry?.extract::<(Bound<'_, PyAny>, Bound<'_, PyAny>)>()?;
                if !keys.is_instance_of::<PyDict>() {
                    return Err(PyValueError::new_err(format!(
                        "translations for {}/{} must be a mapping",
                        language.repr()?,
                        namespace.repr()?
                    )));
                }
                namespace_map(&translations, &language)?.set_item(namespace, keys)?;
            }
        }
        return Ok(translations);
    }

    let directory = py.import("pathlib")?.getattr("Path")?.call1((source,))?;
    if !directory.call_method0("is_dir")?.is_truthy()? {
        return Err(PyValueError::new_err(format!(
            "translation source {} is neither a directory nor an inline mapping",
            source.repr()?
        )));
    }
    let sorted = py.import("builtins")?.getattr("sorted")?;
    for language in sorted
        .call1((directory.call_method0("iterdir")?,))?
        .try_iter()?
    {
        let language = language?;
        if !language.call_method0("is_dir")?.is_truthy()? {
            continue;
        }
        for file in sorted
            .call1((language.call_method1("glob", ("*.json",))?,))?
            .try_iter()?
        {
            let file = file?;
            match read_json(&file) {
                Ok(keys) => namespace_map(&translations, &language.getattr("name")?)?
                    .set_item(file.getattr("stem")?, keys)?,
                Err(error)
                    if error.is_instance_of::<PyOSError>(py)
                        || error.is_instance_of::<PyValueError>(py) =>
                {
                    log.call_method1(
                        "warning",
                        ("Skipping unreadable UI translation file %s", file),
                    )?;
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(translations)
}

#[pyfunction(pass_module)]
fn get_ui_translations<'py>(m: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyDict>> {
    let py = m.py();
    let translations = PyDict::new(py);
    let log = logger(py)?;
    for plugin in loaded_plugins(m)?.iter() {
        let loaded = (|| {
            for source in plugin.getattr("ui_translations")?.try_iter()? {
                for (language, namespaces) in load_source(&source?, &log)?.iter() {
                    let target = namespace_map(&translations, &language)?;
                    for (namespace, keys) in namespaces.cast::<PyDict>()?.iter() {
                        let base = target
                            .get_item(&namespace)?
                            .unwrap_or_else(|| PyDict::new(py).into_any());
                        target.set_item(namespace, merge_translations(&base, keys.cast()?)?)?;
                    }
                }
            }
            Ok::<_, PyErr>(())
        })();
        if let Err(error) = loaded {
            if !error.is_instance_of::<PyException>(py) {
                return Err(error);
            }
            log_error(
                &log,
                "Skipping invalid UI translations from plugin %s",
                &plugin.getattr("name")?,
                &error,
            )?;
        }
    }
    Ok(translations)
}

fn warn_keys(
    keys: &Bound<'_, PyDict>,
    reference: Option<&Bound<'_, PyDict>>,
    language: &Bound<'_, PyAny>,
    namespace: &Bound<'_, PyAny>,
    prefix: &str,
    log: &Bound<'_, PyAny>,
) -> PyResult<()> {
    for (key, value) in keys.iter() {
        let known = match reference {
            Some(reference) => reference.get_item(&key)?,
            None => None,
        };
        let path = format!("{prefix}{key}");
        if let Ok(nested) = value.cast::<PyDict>() {
            warn_keys(
                nested,
                known.as_ref().and_then(|value| value.cast().ok()),
                language,
                namespace,
                &format!("{path}."),
                log,
            )?;
        } else if known.is_none() {
            log.call_method1("warning", (
                "Plugin UI translation for %s/%s sets key %r, which is not in the English reference and may be stale.",
                language, namespace, path,
            ))?;
        }
    }
    Ok(())
}

#[pyfunction]
fn warn_about_unknown_translation_keys(
    plugin_translations: &Bound<'_, PyDict>,
    reference_dir: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let py = plugin_translations.py();
    let log = logger(py)?;
    for (language, namespaces) in plugin_translations.iter() {
        for (namespace, keys) in namespaces.cast::<PyDict>()?.iter() {
            let file = reference_dir.call_method1("joinpath", (format!("{namespace}.json"),))?;
            let reference = match read_json(&file) {
                Ok(reference) => Some(reference),
                Err(error)
                    if error.is_instance_of::<PyOSError>(py)
                        || error.is_instance_of::<PyValueError>(py) =>
                {
                    None
                }
                Err(error) => return Err(error),
            };
            warn_keys(
                keys.cast()?,
                reference.as_ref().and_then(|value| value.cast().ok()),
                &language,
                &namespace,
                "",
                &log,
            )?;
        }
    }
    Ok(())
}

fn install_translations(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let dict = py.get_type::<PyDict>();
    let text = py.get_type::<pyo3::types::PyString>();
    let any = py.import("typing")?.getattr("Any")?;
    let keys = dict.get_item((&text, any))?;
    let namespaces = dict.get_item((&text, keys))?;
    m.add("PluginTranslations", dict.get_item((&text, namespaces))?)?;
    m.add_function(wrap_pyfunction!(merge_translations, m)?)?;
    m.add_function(wrap_pyfunction!(get_ui_translations, m)?)?;
    m.add_function(wrap_pyfunction!(warn_about_unknown_translation_keys, m)?)?;
    cache_function(m, "get_ui_translations")
}

const ROOT_MODELS: &[(&str, &str, &str)] = &[
    ("asset", "assets", "AssetResponse"),
    ("dag", "dags", "DAGResponse"),
    ("dag_run", "dag_run", "DAGRunResponse"),
    ("task", "tasks", "TaskResponse"),
    ("task_instance", "task_instances", "TaskInstanceResponse"),
];

fn destination_roots(destination: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match destination {
        "asset" => ("asset", &["asset"]),
        "dag" | "dag_overview" => ("dag", &["dag"]),
        "dag_run" => ("dag_run", &["dag", "dag_run"]),
        "task" | "task_overview" => ("task", &["dag", "task"]),
        "task_instance" => (
            "task_instance",
            &["dag", "dag_run", "task", "task_instance"],
        ),
        "nav" | "base" | "dashboard" => ("", &[]),
        _ => return None,
    })
}

fn qualified_path(path: &str) -> Option<(&str, &str)> {
    path.split_once('.').filter(|(root, rest)| {
        !rest.is_empty() && ROOT_MODELS.iter().any(|&(name, _, _)| name == *root)
    })
}

struct Models<'py> {
    py: Python<'py>,
    fields: Bound<'py, PyDict>,
    typing: Bound<'py, PyModule>,
    union_type: Bound<'py, PyAny>,
}

impl<'py> Models<'py> {
    fn new(py: Python<'py>) -> PyResult<Self> {
        Ok(Self {
            py,
            fields: PyDict::new(py),
            typing: py.import("typing")?,
            union_type: py.import("types")?.getattr("UnionType")?,
        })
    }

    fn unwrap(&self, mut annotation: Bound<'py, PyAny>) -> PyResult<Option<Bound<'py, PyAny>>> {
        let py = self.py;
        loop {
            let origin = self.typing.call_method1("get_origin", (&annotation,))?;
            if annotation.is(self.typing.getattr("Any")?) {
                return Ok(None);
            }
            let args = self.typing.call_method1("get_args", (&annotation,))?;
            let args = args.cast::<PyTuple>()?;
            if origin.is(self.typing.getattr("Annotated")?) {
                annotation = args.get_item(0)?;
            } else if origin.is(self.typing.getattr("Union")?) || origin.is(&self.union_type) {
                let mut members = args
                    .iter()
                    .filter(|arg| !arg.is(py.None().bind(py).get_type()));
                let Some(member) = members.next() else {
                    return Ok(None);
                };
                if members.next().is_some() {
                    return Ok(None);
                }
                annotation = member;
            } else if origin.is(py.get_type::<PyList>())
                || origin.is(py.get_type::<PySet>())
                || origin.is(py.get_type::<PyFrozenSet>())
                || origin.is(py.get_type::<PyTuple>())
            {
                if args.is_empty() {
                    return Ok(None);
                }
                annotation = args.get_item(0)?;
            } else {
                return Ok(Some(annotation));
            }
        }
    }

    fn model_fields(&self, model: &Bound<'py, PyAny>) -> PyResult<Option<Bound<'py, PyDict>>> {
        if let Some(fields) = self.fields.get_item(model)? {
            return Ok(Some(fields.cast_into()?));
        }
        let Some(fields) = getattr_optional(model, "model_fields")? else {
            return Ok(None);
        };
        let serialized = PyDict::new(self.py);
        for (name, field) in fields.cast::<PyDict>()?.iter() {
            let mut alias = field.getattr("serialization_alias")?;
            if !alias.is_truthy()? {
                alias = field.getattr("alias")?;
            }
            serialized.set_item(
                if alias.is_truthy()? { alias } else { name },
                field.getattr("annotation")?,
            )?;
        }
        if let Some(computed) = getattr_optional(model, "model_computed_fields")? {
            for (name, field) in computed.cast::<PyDict>()?.iter() {
                let alias = field.getattr("alias")?;
                serialized.set_item(
                    if alias.is_truthy()? { alias } else { name },
                    field.getattr("return_type")?,
                )?;
            }
        }
        self.fields.set_item(model, &serialized)?;
        Ok(Some(serialized))
    }

    fn invalid_path(&self, path: &str, root: &str) -> PyResult<Option<String>> {
        let &(_, file, name) = ROOT_MODELS
            .iter()
            .find(|&&(name, _, _)| name == root)
            .expect("destination roots have response models");
        let module = format!("airflow.api_fastapi.core_api.datamodels.{file}");
        let mut current = self.py.import(&module)?.getattr(name)?;
        let segments = qualified_path(path)
            .filter(|(head, _)| *head == root)
            .map_or(path, |(_, rest)| rest);
        for segment in segments.split('.') {
            let Some(annotation) = self.unwrap(current)? else {
                return Ok(None);
            };
            let origin = self.typing.call_method1("get_origin", (&annotation,))?;
            let base = if origin.is_none() {
                &annotation
            } else {
                &origin
            };
            if let Ok(class) = base.cast::<PyType>() {
                if class.is_subclass_of::<PyDict>()? {
                    return Ok(None);
                }
            }
            let fields = self.model_fields(base)?;
            let model = getattr_optional(base, "__name__")?.unwrap_or(base.repr()?.into_any());
            let Some(fields) = fields else {
                return Ok(Some(format!(
                    "'{path}' reads '{segment}' from {model}, which has no fields"
                )));
            };
            if let Some(field) = fields.get_item(segment)? {
                current = field;
            } else {
                let close = self
                    .py
                    .import("difflib")?
                    .call_method1("get_close_matches", (segment, fields.keys(), 1))?;
                let hint = if close.is_truthy()? {
                    format!(" (did you mean '{}'?)", close.get_item(0)?)
                } else {
                    String::new()
                };
                return Ok(Some(format!(
                    "'{path}' names no field '{segment}' on {model}{hint}"
                )));
            }
        }
        Ok(None)
    }
}

fn getattr_optional<'py>(
    obj: &Bound<'py, PyAny>,
    name: &str,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    match obj.getattr(name) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is_instance_of::<pyo3::exceptions::PyAttributeError>(obj.py()) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn scope_values<'py>(scope: &Bound<'py, PyAny>) -> PyResult<Option<Bound<'py, PyDict>>> {
    let Ok(scope) = scope.cast::<PyDict>() else {
        return Ok(None);
    };
    let normalized = PyDict::new(scope.py());
    for (path, values) in scope.iter() {
        let Ok(path) = path.cast::<PyString>() else {
            return Ok(None);
        };
        if path.to_str()?.trim().is_empty() {
            return Ok(None);
        }
        if values.is_none() {
            continue;
        }
        if !(values.is_instance_of::<PyList>() || values.is_instance_of::<PyTuple>()) {
            return Ok(None);
        }
        let values = scope
            .py()
            .get_type::<PyList>()
            .call1((values,))?
            .cast_into::<PyList>()?;
        if values
            .iter()
            .any(|value| !value.is_instance_of::<PyString>())
        {
            return Ok(None);
        }
        normalized.set_item(path, values)?;
    }
    Ok(Some(normalized))
}

fn validate_scope(
    plugin: &Bound<'_, PyAny>,
    view: &Bound<'_, PyDict>,
    kind: &str,
    models: &Models<'_>,
    log: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    let Some(scope) = view.get_item("applies_to")? else {
        return Ok(true);
    };
    if scope.is_none() {
        return Ok(true);
    }
    let name = view.get_item("name")?;
    let Some(normalized) = scope_values(&scope)? else {
        log.call_method1("warning", (
            "Plugin '%s' has %s '%s' with an invalid 'applies_to'. The scoping will be ignored.", plugin, kind, name,
        ))?;
        view.del_item("applies_to")?;
        return Ok(true);
    };
    view.set_item("applies_to", &normalized)?;
    let destination = view.get_item("destination")?;
    let destination = match &destination {
        Some(value) => match value.cast::<PyString>() {
            Ok(value) => value.to_str()?,
            Err(_) => return Ok(true),
        },
        None => "nav",
    };
    let Some((entity, available)) = destination_roots(destination) else {
        return Ok(true);
    };

    for (path, values) in normalized.iter() {
        if !values.is_truthy()? {
            continue;
        }
        let path = path.cast::<PyString>()?.to_str()?;
        let qualified = qualified_path(path);
        let root = qualified.map_or(entity, |(root, _)| root);
        if !available.contains(&root) {
            log.call_method1("warning", (
                "Plugin '%s' has %s '%s' with destination '%s', which cannot evaluate '%s'. The path will be ignored.",
                plugin, kind, &name, destination, path,
            ))?;
            continue;
        }
        let Some(error) = models.invalid_path(path, root)? else {
            continue;
        };
        if qualified.is_none() {
            let mut known_elsewhere = false;
            for &(other, _, _) in ROOT_MODELS.iter().filter(|&&(other, _, _)| other != root) {
                if models.invalid_path(path, other)?.is_none() {
                    known_elsewhere = true;
                    break;
                }
            }
            if known_elsewhere {
                log.call_method1("warning", (
                    "Plugin '%s' has %s '%s' with an 'applies_to' path '%s' that no %s has. It is skipped here.",
                    plugin, kind, &name, path, root,
                ))?;
                continue;
            }
        }
        log.call_method1("error", (
            "Plugin '%s' has %s '%s' with an 'applies_to' path that matches no field: %s. It will not be loaded.",
            plugin, kind, &name, error,
        ))?;
        return Ok(false);
    }
    Ok(true)
}

fn text_field(dict: &Bound<'_, PyDict>, key: &str) -> PyResult<Option<String>> {
    match dict.get_item(key)? {
        Some(value) if value.is_instance_of::<PyString>() => Ok(Some(value.extract()?)),
        _ => Ok(None),
    }
}

fn invalid_action(action: &Bound<'_, PyDict>) -> PyResult<Option<&'static str>> {
    let Some(name) = text_field(action, "name")?.filter(|value| !value.is_empty()) else {
        return Ok(Some("'name' must be a non-empty string"));
    };
    let kind = text_field(action, "action_type")?;
    let target = match kind.as_deref() {
        Some("link") => "href",
        Some("react") => "bundle_url",
        _ => return Ok(Some("'action_type' must be one of ['link', 'react']")),
    };
    if !matches!(
        text_field(action, "destination")?.as_deref(),
        Some("dag" | "dag_run" | "task_instance")
    ) {
        return Ok(Some(
            "'destination' must be one of ['dag', 'dag_run', 'task_instance']",
        ));
    }
    if text_field(action, target)?.is_none_or(|value| value.is_empty()) {
        return Ok(Some(
            "'href' or 'bundle_url' must be a non-empty string for this action type",
        ));
    }
    if target == "bundle_url" && (name.trim().is_empty() || name == "AirflowPlugin") {
        return Ok(Some(
            "'name' cannot be blank or 'AirflowPlugin' for React actions",
        ));
    }
    for key in ["icon", "icon_dark_mode"] {
        if action
            .get_item(key)?
            .is_some_and(|icon| !icon.is_none() && !icon.is_instance_of::<PyString>())
        {
            return Ok(Some(
                "'icon' and 'icon_dark_mode' must be strings or absent",
            ));
        }
    }
    let allowed = [
        "name",
        "action_type",
        "destination",
        target,
        "icon",
        "icon_dark_mode",
        "applies_to",
    ];
    for (key, _) in action.iter() {
        if key
            .cast::<PyString>()
            .ok()
            .and_then(|key| key.to_str().ok())
            .is_none_or(|key| !allowed.contains(&key))
        {
            return Ok(Some("unknown action key"));
        }
    }
    Ok(None)
}

fn remove_entries(collection: &Bound<'_, PyAny>, removed: &Bound<'_, PyList>) -> PyResult<()> {
    for item in removed.iter() {
        collection.call_method1("remove", (item,))?;
    }
    Ok(())
}

#[pyfunction(pass_module)]
fn _get_ui_plugins<'py>(
    m: &Bound<'py, PyModule>,
) -> PyResult<(Bound<'py, PyList>, Bound<'py, PyList>)> {
    let py = m.py();
    let log = logger(py)?;
    let plugins = loaded_plugins(m)?;
    let models = Models::new(py)?;
    let routes = PyDict::new(py);
    let component_names = PyDict::new(py);
    let external = PyList::empty(py);
    let react = PyList::empty(py);

    // React App names take precedence over React actions in every plugin order.
    for plugin in plugins.iter() {
        let name = plugin.getattr("name")?;
        for item in plugin.getattr("react_apps")?.try_iter()? {
            let Ok(app) = item?.cast_into::<PyDict>() else {
                continue;
            };
            if let Some(component) = text_field(&app, "name")? {
                component_names.call_method1("setdefault", (component, &name))?;
            }
        }
    }

    for plugin in plugins.iter() {
        let name = plugin.getattr("name")?;
        let mut removals = Vec::new();
        for (field, kind, result) in [
            ("external_views", "an external view", Some(&external)),
            ("react_apps", "a React App", Some(&react)),
            ("ui_actions", "a UI action", None),
        ] {
            let entries = plugin.getattr(field)?;
            let removed = PyList::empty(py);
            for entry in entries.try_iter()? {
                let entry = entry?;
                let Ok(view) = entry.cast::<PyDict>() else {
                    log.call_method1(
                        "warning",
                        (
                            "Plugin '%s' has %s that is not a dictionary. It will not be loaded.",
                            &name,
                            kind,
                        ),
                    )?;
                    removed.append(entry)?;
                    continue;
                };
                if result.is_none() {
                    if let Some(error) = invalid_action(view)? {
                        log.call_method1(
                            "warning",
                            (
                                "Plugin '%s' has a UI action that will not be loaded: %s.",
                                &name,
                                error,
                            ),
                        )?;
                        removed.append(entry)?;
                        continue;
                    }
                }
                if !validate_scope(&name, view, kind, &models, &log)? {
                    removed.append(entry)?;
                    continue;
                }

                if let Some(result) = result {
                    let Some(route) = view.get_item("url_route")?.filter(|route| !route.is_none())
                    else {
                        continue;
                    };
                    if let Some(owner) = routes.get_item(&route)? {
                        log.call_method1("warning", ("Plugin '%s' has %s with a URL route '%s' that conflicts with plugin '%s'.", &name, kind, route, owner))?;
                        removed.append(entry)?;
                    } else {
                        routes.set_item(route, &name)?;
                        result.append(entry)?;
                    }
                } else if text_field(view, "action_type")?.as_deref() == Some("react") {
                    let component = view.get_item("name")?.expect("validated React action name");
                    let owner = component_names
                        .get_item(&component)?
                        .filter(|owner| !owner.is_none());
                    if let Some(owner) = owner {
                        log.call_method1("warning", ("Plugin '%s' has a React UI action named '%s' that conflicts with a component from plugin '%s'.", &name, component, owner))?;
                        removed.append(entry)?;
                    } else {
                        component_names.set_item(component, &name)?;
                    }
                }
            }
            removals.push((entries, removed));
        }
        for (entries, removed) in removals {
            remove_entries(&entries, &removed)?;
        }
    }
    Ok((external, react))
}

fn install_ui(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(_get_ui_plugins, m)?)?;
    cache_function(m, "_get_ui_plugins")
}
