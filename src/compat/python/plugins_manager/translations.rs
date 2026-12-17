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

use pyo3::exceptions::{PyException, PyOSError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyDict, PyModule};

use super::{cache_function, copy_dict, loaded_plugins, log_error, logger};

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

pub(super) fn install(m: &Bound<'_, PyModule>) -> PyResult<()> {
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
