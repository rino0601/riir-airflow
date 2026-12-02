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

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFrozenSet, PyList, PyModule, PySet, PyString, PyTuple, PyType};

use super::{cache_function, loaded_plugins, logger};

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

pub(super) fn install(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(_get_ui_plugins, m)?)?;
    cache_function(m, "_get_ui_plugins")
}
