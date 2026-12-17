use super::*;

pub(super) fn install(m: &Bound<'_, PyModule>) -> PyResult<()> {
    definitions::install(m)?;
    registry::install(m)?;
    m.add_function(wrap_pyfunction!(get_file_suffix, m)?)?;
    m.add_function(wrap_pyfunction!(_normalize_extensions, m)?)?;
    m.add_function(wrap_pyfunction!(find_file_dag_definitions, m)?)
}

#[pyfunction]
pub(super) fn get_file_suffix<'py>(definition: &Obj<'py>) -> PyResult<Obj<'py>> {
    let py = definition.py();
    if definition.is_instance_of::<PyString>() {
        return py
            .import("os.path")?
            .call_method1("splitext", (definition,))?
            .get_item(1)?
            .call_method0("lower");
    }
    if definition.is_instance(&py.import("pathlib")?.getattr("Path")?)? {
        return definition.getattr("suffix")?.call_method0("lower");
    }
    if definition.is_instance(&base(py, "FileDagDefinition")?)? {
        return definition.getattr("suffix");
    }
    Ok(py.None().into_bound(py))
}

#[pyfunction]
pub(super) fn _normalize_extensions(extensions: &Obj<'_>) -> PyResult<Vec<String>> {
    extensions
        .try_iter()?
        .map(|ext| {
            let ext = ext?.extract::<String>()?.to_lowercase();
            Ok(if ext.starts_with('.') {
                ext
            } else {
                format!(".{ext}")
            })
        })
        .collect()
}

#[pyfunction]
pub(super) fn handles_suffix(slf: &Obj<'_>, definition: &Obj<'_>) -> PyResult<bool> {
    let suffix = get_file_suffix(definition)?;
    Ok(suffix.is_truthy()? && slf.getattr("supported_extensions")?.contains(suffix)?)
}

#[pyfunction]
pub(super) fn find_file_dag_definitions<'py>(
    root: &Obj<'py>,
    supported_extensions: &Obj<'py>,
) -> PyResult<Obj<'py>> {
    let py = root.py();
    let extensions = _normalize_extensions(supported_extensions)?;
    let paths = if root.call_method0("is_file")?.is_truthy()? {
        PyList::new(py, [root])?.into_any()
    } else {
        let kw = PyDict::new(py);
        kw.set_item("fallback", "glob")?;
        let syntax = conf(py)?.call_method(
            "get_mandatory_value",
            ("core", "DAG_IGNORE_FILE_SYNTAX"),
            Some(&kw),
        )?;
        py.import("airflow.sdk._shared.module_loading.file_discovery")?
            .call_method1("find_path_from_directory", (root, ".airflowignore", syntax))?
    };
    let path = py.import("pathlib")?.getattr("Path")?;
    let mut files = vec![];
    for p in paths.try_iter()? {
        let p = path.call1((p?,))?;
        if p.call_method0("is_file")?.is_truthy()?
            && !p.getattr("parts")?.contains("__pycache__")?
            && extensions.contains(&get_file_suffix(&p)?.extract()?)
        {
            files.push(p);
        }
    }
    let result = PyList::empty(py);
    let cls = base(py, "FilesystemDagDefinition")?;
    for p in prefer_source(py, files)? {
        result.append(cls.call1((p,))?)?;
    }
    result.call_method0("__iter__")
}

// Compare stems only among candidates the importer accepts.
pub(super) fn prefer_source<'py>(py: Python<'py>, files: Vec<Obj<'py>>) -> PyResult<Vec<Obj<'py>>> {
    let sources = PySet::empty(py)?;
    let mut candidates = vec![];
    for file in files {
        let stem = py
            .import("os.path")?
            .call_method1("splitext", (&file,))?
            .get_item(0)?;
        let suffix = get_file_suffix(&file)?;
        if suffix.eq(".py")? {
            sources.add(&stem)?;
        }
        candidates.push((file, stem, suffix.eq(".pyc")?));
    }
    let mut out = vec![];
    for (file, stem, compiled) in candidates {
        if !compiled || !sources.contains(stem)? {
            out.push(file);
        }
    }
    Ok(out)
}
