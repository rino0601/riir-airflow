use super::*;

#[pyfunction]
fn read_bytes<'py>(slf: &Obj<'py>) -> PyResult<Obj<'py>> {
    let cached = slf.getattr("_content")?;
    if !cached.is_none() {
        return Ok(cached);
    }
    let file = slf
        .py()
        .import("zipfile")?
        .call_method1("ZipFile", (slf.getattr("zip_path")?,))?;
    let data = within(&file, |z| {
        z.call_method1("read", (slf.getattr("file_path")?,))
    })?;
    slf.setattr("_content", &data)?;
    Ok(data)
}
#[pyfunction]
fn sibling<'py>(slf: &Obj<'py>, relpath: &Obj<'py>) -> PyResult<Obj<'py>> {
    let py = slf.py();
    let path = py.import("posixpath")?;
    let base = path
        .call_method1("dirname", (slf.getattr("file_path")?,))?
        .extract::<String>()?;
    let member = path
        .call_method1("normpath", (path.call_method1("join", (&base, relpath))?,))?
        .extract::<String>()?;
    let inside = if base.is_empty() {
        member != ".." && !member.starts_with("../")
    } else {
        member == base || member.starts_with(&format!("{base}/"))
    };
    if member.starts_with('/') || !inside {
        return Err(PyValueError::new_err(format!(
            "{} resolves outside the Dag file's directory",
            relpath.repr()?
        )));
    }
    py.import("zipfile")?
        .call_method1("Path", (slf.getattr("zip_path")?, member))
}

#[pyclass]
struct MemberContext {
    member: Py<PyAny>,
    temporary: bool,
    stack: Py<PyAny>,
}
#[pymethods]
impl MemberContext {
    fn __enter__<'py>(&self, py: Python<'py>) -> PyResult<Obj<'py>> {
        let member = self.member.bind(py);
        let stack = self.stack.bind(py);
        let result = (|| {
            if self.temporary {
                let kw = PyDict::new(py);
                kw.set_item("ignore_cleanup_errors", true)?;
                let tmp =
                    py.import("tempfile")?
                        .call_method("TemporaryDirectory", (), Some(&kw))?;
                let dir = stack.call_method1("enter_context", (tmp,))?;
                let path = py.import("pathlib")?.getattr("Path")?;
                let name = path
                    .call1((member.getattr("file_path")?,))?
                    .getattr("name")?;
                let file = path.call1((dir, name))?;
                file.call_method1("write_bytes", (member.call_method0("read_bytes")?,))?;
                return Ok(file);
            }
            stack.call_method1("enter_context", (py.import(ZIP)?.getattr("_path_lock")?,))?;
            let paths = py.import("sys")?.getattr("path")?;
            let path = member.getattr("zip_path")?.str()?;
            if !paths.contains(&path)? {
                paths.call_method1("insert", (0, &path))?;
                stack.call_method1(
                    "callback",
                    (wrap_pyfunction!(remove_path, py)?, paths, path),
                )?;
            }
            Ok(py.None().into_bound(py))
        })();
        if result.is_err() {
            stack.call_method0("close")?;
        }
        result
    }
    fn __exit__(
        &self,
        py: Python<'_>,
        ty: &Obj<'_>,
        value: &Obj<'_>,
        tb: &Obj<'_>,
    ) -> PyResult<()> {
        self.stack
            .bind(py)
            .call_method1("__exit__", (ty, value, tb))?;
        Ok(())
    }
}
#[pyfunction]
fn remove_path(paths: &Obj<'_>, path: &Obj<'_>) -> PyResult<()> {
    if paths.contains(path)? {
        paths.call_method1("remove", (path,))?;
    }
    Ok(())
}
fn context(slf: &Obj<'_>, temporary: bool) -> PyResult<MemberContext> {
    Ok(MemberContext {
        member: slf.clone().unbind(),
        temporary,
        stack: slf
            .py()
            .import("contextlib")?
            .call_method0("ExitStack")?
            .unbind(),
    })
}
#[pyfunction]
fn as_file(slf: &Obj<'_>) -> PyResult<MemberContext> {
    context(slf, true)
}
#[pyfunction]
fn import_context(slf: &Obj<'_>) -> PyResult<MemberContext> {
    context(slf, false)
}

#[pyfunction(signature=(slf,internal_importers=None,extensions=None))]
fn __init__(
    slf: &Obj<'_>,
    internal_importers: Option<&Obj<'_>>,
    extensions: Option<&Obj<'_>>,
) -> PyResult<()> {
    let py = slf.py();
    if let Some(e) = extensions {
        slf.setattr("supported_extensions", _normalize_extensions(e)?)?;
    }
    let registry = base(py, "DagImporterRegistry")?.call1((false,))?;
    slf.setattr("_registry", &registry)?;
    match internal_importers {
        None => {
            registry.call_method1(
                "register",
                (py.import(PYTHON)?.getattr("PythonDagImporter")?.call0()?,),
            )?;
        }
        Some(items) if items.is_instance_of::<PyList>() => {
            for spec in registry::specs(items, "internal_importers of ZipImporter")? {
                registry.call_method1("register", (spec.build()?, spec.extensions))?;
            }
        }
        Some(items) if items.is_instance_of::<PyDict>() => {
            for (ext, cfg) in items.cast::<PyDict>()?.iter() {
                let exts = vec![ext.extract::<String>()?];
                if cfg.is_instance(&base(py, "AbstractDagImporter")?)? {
                    registry.call_method1("register", (cfg, exts))?;
                } else if cfg.is_instance_of::<PyDict>() {
                    for spec in registry::specs(
                        PyList::new(py, [cfg])?.as_any(),
                        &format!("internal_importers configuration for extension '{ext}'"),
                    )? {
                        registry.call_method1(
                            "register",
                            (
                                spec.build()?,
                                spec.extensions
                                    .filter(|e| !e.is_empty())
                                    .unwrap_or_else(|| exts.clone()),
                            ),
                        )?;
                    }
                } else {
                    return Err(registry::config_error(
                        py,
                        format!(
                            "Invalid internal importer configuration for extension '{ext}': expected AbstractDagImporter or dictionary, got {}.",
                            cfg.get_type().name()?
                        ),
                    ));
                }
            }
        }
        Some(items) => {
            return Err(registry::config_error(
                py,
                format!(
                    "Field 'internal_importers' must be a list or dictionary, got {}.",
                    items.get_type().name()?
                ),
            ));
        }
    }
    Ok(())
}
#[pyfunction(signature=(slf,bundle,*,safe_mode=true))]
fn list_dag_definitions<'py>(
    slf: &Obj<'py>,
    bundle: &Obj<'py>,
    safe_mode: bool,
) -> PyResult<Obj<'py>> {
    let py = slf.py();
    let root = bundle.getattr("path")?;
    let registry = slf.getattr("_registry")?;
    let archives = find_file_dag_definitions(&root, &slf.getattr("supported_extensions")?)?;
    let expand = py.import("functools")?.call_method1(
        "partial",
        (
            wrap_pyfunction!(expand_archive, py)?,
            registry,
            root,
            safe_mode,
        ),
    )?;
    let members = py
        .import("builtins")?
        .call_method1("map", (expand, archives))?;
    py.import("itertools")?
        .getattr("chain")?
        .call_method1("from_iterable", (members,))
}

// Keep one archive open and defer decompression until the consumer asks
// for a member. Safe mode caches the bytes only on that definition.
#[pyclass]
struct Members {
    archive: Py<PyAny>,
    root: Py<PyAny>,
    path: Py<PyAny>,
    names: std::vec::IntoIter<Py<PyAny>>,
    owners: Py<PyDict>,
    safe_mode: bool,
}
#[pymethods]
impl Members {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }
    fn __next__<'py>(&mut self, py: Python<'py>) -> PyResult<Option<Obj<'py>>> {
        let member = py.import(ZIP)?.getattr("ZipMemberDagDefinition")?;
        let z = self.archive.bind(py);
        for name in self.names.by_ref() {
            let def = member.call1((self.path.bind(py), &name))?;
            if self.safe_mode {
                let owner = self.owners.bind(py).as_any().get_item(&name)?;
                let check = z.call_method1("read", (&name,)).and_then(|data| {
                    def.setattr("_content", data)?;
                    owner
                        .call_method1("might_contain_dag", (&def, true))?
                        .is_truthy()
                });
                match check {
                    Ok(true) => (),
                    Ok(false) => continue,
                    Err(e) => {
                        return Ok(Some(discovery_error(
                            &def,
                            self.root.bind(py),
                            "ZIP member",
                            e,
                        )?));
                    }
                }
            }
            return Ok(Some(def));
        }
        z.call_method0("close")?;
        Ok(None)
    }
}

#[pyfunction]
fn expand_archive<'py>(
    registry: &Obj<'py>,
    root: &Obj<'py>,
    safe_mode: bool,
    archive: &Obj<'py>,
) -> PyResult<Obj<'py>> {
    let py = root.py();
    let path = py.import("pathlib")?.getattr("Path")?;
    let file = archive.getattr("path")?;
    let z = match py.import("zipfile")?.call_method1("ZipFile", (&file,)) {
        Ok(z) => z,
        Err(e) => {
            return Ok(
                PyList::new(py, [discovery_error(archive, root, "ZIP archive", e)?])?.into_any(),
            );
        }
    };
    let mut files = vec![];
    let owners = PyDict::new(py);
    for name in z.call_method0("namelist")?.try_iter()? {
        let name = name?;
        let s = name.cast::<PyString>()?.to_str()?;
        if s.ends_with('/') || s.starts_with("__MACOSX/") {
            continue;
        }
        let p = path.call1((&name,))?;
        let parts = p.getattr("parts")?;
        if p.call_method0("is_absolute")?.is_truthy()?
            || parts.contains("..")?
            || parts.contains("__pycache__")?
        {
            continue;
        }
        let owner = registry.call_method1("get_importer", (&name,))?;
        if !owner.is_none() {
            owners.set_item(&name, owner)?;
            files.push(name);
        }
    }
    let names = prefer_source(py, files)?
        .into_iter()
        .map(Bound::unbind)
        .collect::<Vec<_>>()
        .into_iter();
    Ok(Bound::new(
        py,
        Members {
            archive: z.unbind(),
            root: root.clone().unbind(),
            path: file.unbind(),
            names,
            owners: owners.unbind(),
            safe_mode,
        },
    )?
    .into_any())
}
#[pyfunction]
fn import_definition<'py>(
    slf: &Obj<'py>,
    definition: &Obj<'py>,
    bundle: &Obj<'py>,
) -> PyResult<Obj<'py>> {
    let py = slf.py();
    let name = definition.getattr("file_path")?;
    let owner = slf
        .getattr("_registry")?
        .call_method1("get_importer", (&name,))?;
    if owner.is_none() {
        let result = base(py, "DagImportResult")?.call1((definition,))?;
        let loc = definition.call_method1("get_relative_loc", (bundle.getattr("path")?,))?;
        let error = base(py, "DagImportError")?.call1((
            loc,
            format!("No internal importer registered for zip member {name}"),
        ))?;
        result.getattr("errors")?.call_method1("append", (error,))?;
        return Ok(result);
    }
    owner.call_method1("import_definition", (definition, bundle))
}
#[pyfunction(signature=(slf,definition,dag_id=None))]
fn get_source_code<'py>(
    slf: &Obj<'py>,
    definition: &Obj<'py>,
    dag_id: Option<&str>,
) -> PyResult<Obj<'py>> {
    let owner = slf
        .getattr("_registry")?
        .call_method1("get_importer", (definition,))?;
    if owner.is_none() {
        return Err(PyValueError::new_err(format!(
            "No internal importer to read source for {}",
            definition.repr()?
        )));
    }
    owner.call_method1("get_source_code", (definition, dag_id))
}
pub(super) fn install(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add("_path_lock", py.import("threading")?.call_method0("RLock")?)?;
    definitions::file_class(
        m,
        &methods!(m, read_bytes, sibling, as_file, import_context),
        true,
    )?;
    let ns = methods!(
        m,
        __init__,
        list_dag_definitions,
        import_definition,
        get_source_code
    );
    ns.set_item(
        "can_handle",
        py.import("functools")?
            .call_method1("partialmethod", (wrap_pyfunction!(handles_suffix, m)?,))?,
    )?;
    ns.set_item("supported_extensions", vec![".zip"])?;
    class(m, "ZipImporter", base(py, "AbstractDagImporter")?, &ns)?;
    Ok(())
}
