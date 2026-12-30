use super::*;
use crate::dag_discovery::{Error, discover};
use std::path::PathBuf;
use std::rc::Rc;

impl From<Error> for PyErr {
    fn from(error: Error) -> Self {
        match error {
            Error::Read(e) => e.into(),
            Error::Loop(path) => pyo3::exceptions::PyRuntimeError::new_err(format!(
                "Repeated DAG directory {}",
                path.display()
            )),
            Error::Pattern(message) => PyValueError::new_err(message),
        }
    }
}

pub(super) fn install(m: &Bound<'_, PyModule>) -> PyResult<()> {
    install_definitions(m)?;
    install_registry(m)?;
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
        let regexp = match syntax.extract::<String>()?.as_str() {
            "regexp" => true,
            "glob" | "" => false,
            other => {
                return Err(PyValueError::new_err(format!(
                    "Unsupported ignore syntax {other}"
                )));
            }
        };
        let root = root.extract::<PathBuf>()?;
        let paths = discover::<PyErr>(&root, regexp, |pattern| {
            let re = py.import("re")?;
            let compiled = match re.call_method1("compile", (pattern,)) {
                Ok(value) => value,
                Err(e) if e.is_instance(py, &re.getattr("error")?) => return Ok(None),
                Err(e) => return Err(e),
            };
            let base = &root;
            Ok(Some(Rc::new(move |path, _| {
                let relative = path.strip_prefix(base).unwrap_or(path);
                Ok((!compiled
                    .call_method1("search", (relative.as_os_str(),))?
                    .is_none())
                .then_some(true))
            })))
        })?;
        PyList::new(py, paths)?.into_any()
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

pub(super) fn record<'py>(
    m: &Bound<'py, PyModule>,
    name: &str,
    parent: Obj<'py>,
    ns: &Bound<'py, PyDict>,
    fields: &[&str],
) -> PyResult<Obj<'py>> {
    let py = m.py();
    let annotations = PyDict::new(py);
    for field in fields {
        annotations.set_item(*field, py.import("typing")?.getattr("Any")?)?;
    }
    ns.set_item("__annotations__", annotations)?;
    let cls = class(m, name, parent, ns)?;
    py.import("dataclasses")?.call_method1("dataclass", (cls,))
}

pub(super) fn file_class(
    m: &Bound<'_, PyModule>,
    ns: &Bound<'_, PyDict>,
    archive: bool,
) -> PyResult<()> {
    let py = m.py();
    let property = py.import("builtins")?.getattr("property")?;
    ns.set_item("suffix", property.call1((wrap_pyfunction!(suffix, m)?,))?)?;
    ns.set_item(
        "freshness_token",
        property.call1((wrap_pyfunction!(freshness_token, m)?,))?,
    )?;
    let bind = py.import("functools")?.getattr("partialmethod")?;
    ns.set_item(
        "get_relative_loc",
        bind.call1((wrap_pyfunction!(get_relative_loc, m)?,))?,
    )?;
    ns.set_item("__repr__", bind.call1((wrap_pyfunction!(__repr__, m)?,))?)?;
    let parent = m
        .getattr("FileDagDefinition")
        .or_else(|_| base(py, "FileDagDefinition"))?;
    if archive {
        let kw = PyDict::new(py);
        kw.set_item("default", py.None())?;
        kw.set_item("compare", false)?;
        kw.set_item("repr", false)?;
        ns.set_item(
            "_content",
            py.import("dataclasses")?
                .call_method("field", (), Some(&kw))?,
        )?;
        record(
            m,
            "ZipMemberDagDefinition",
            parent,
            ns,
            &["zip_path", "file_path", "_content"],
        )?;
    } else {
        record(m, "FilesystemDagDefinition", parent, ns, &["path"])?;
    }
    Ok(())
}

#[pyfunction]
fn read_bytes<'py>(slf: &Obj<'py>) -> PyResult<Obj<'py>> {
    slf.getattr("path")?.call_method0("read_bytes")
}
#[pyfunction(signature=(slf,encoding="utf-8"))]
fn read_text<'py>(slf: &Obj<'py>, encoding: &str) -> PyResult<Obj<'py>> {
    slf.call_method0("read_bytes")?
        .call_method1("decode", (encoding,))
}
#[pyfunction]
fn sibling<'py>(slf: &Obj<'py>, relpath: &Obj<'py>) -> PyResult<Obj<'py>> {
    let dir = slf
        .getattr("path")?
        .getattr("parent")?
        .call_method0("resolve")?;
    let target = dir
        .call_method1("joinpath", (relpath,))?
        .call_method0("resolve")?;
    if !target
        .call_method1("is_relative_to", (&dir,))?
        .is_truthy()?
    {
        return Err(PyValueError::new_err(format!(
            "{} resolves outside the Dag file's directory {}",
            relpath.repr()?,
            dir.str()?.repr()?
        )));
    }
    Ok(target)
}
#[pyfunction]
fn as_file<'py>(slf: &Obj<'py>) -> PyResult<Obj<'py>> {
    slf.py()
        .import("contextlib")?
        .call_method1("nullcontext", (slf.getattr("path")?,))
}
#[pyfunction]
fn import_context<'py>(slf: &Obj<'py>) -> PyResult<Obj<'py>> {
    slf.py().import("contextlib")?.call_method0("nullcontext")
}
#[pyfunction]
fn suffix<'py>(slf: &Obj<'py>) -> PyResult<Obj<'py>> {
    if slf.hasattr("zip_path")? {
        get_file_suffix(&slf.getattr("file_path")?)
    } else {
        get_file_suffix(&slf.getattr("path")?)
    }
}
fn path<'py>(slf: &Obj<'py>) -> PyResult<Obj<'py>> {
    slf.getattr(if slf.hasattr("zip_path")? {
        "zip_path"
    } else {
        "path"
    })
}
#[pyfunction]
fn freshness_token(slf: &Obj<'_>) -> PyResult<String> {
    let stat = match path(slf)?.call_method0("stat") {
        Ok(s) => s,
        Err(e) if e.is_instance_of::<pyo3::exceptions::PyOSError>(slf.py()) => {
            return Ok(String::new());
        }
        Err(e) => return Err(e),
    };
    let mut token = format!(
        "{}-{}",
        stat.getattr("st_mtime_ns")?,
        stat.getattr("st_size")?
    );
    if slf.hasattr("zip_path")? {
        token.push_str(&format!("-{}", slf.getattr("file_path")?));
    }
    Ok(token)
}
#[pyfunction(signature=(slf,root=None))]
fn get_relative_loc<'py>(
    slf: &Obj<'py>,
    root: Option<&Obj<'py>>,
) -> PyResult<Bound<'py, PyString>> {
    let mut p = path(slf)?;
    if let Some(root) = root {
        match p.call_method1("relative_to", (root,)) {
            Ok(r) => p = r,
            Err(e) if e.is_instance_of::<PyValueError>(slf.py()) => (),
            Err(e) => return Err(e),
        }
    }
    if slf.hasattr("zip_path")? {
        p = p.call_method1("joinpath", (slf.getattr("file_path")?,))?;
    }
    p.str()
}
#[pyfunction]
fn __repr__<'py>(slf: &Obj<'py>) -> PyResult<Bound<'py, PyString>> {
    get_relative_loc(slf, None)
}
#[pyfunction]
fn success(slf: &Obj<'_>) -> PyResult<bool> {
    Ok(!slf.getattr("errors")?.is_truthy()?)
}
#[pyfunction]
fn format_message(slf: &Obj<'_>) -> PyResult<String> {
    let line = slf.getattr("line_number")?;
    let col = slf.getattr("column_number")?;
    let loc = if line.is_none() {
        String::new()
    } else if col.is_none() {
        format!(" (line {line})")
    } else {
        format!(" (line {line}, column {col})")
    };
    let mut msg = format!(
        "Error in {}{loc} [{}]: {}",
        slf.getattr("source_reference")?,
        slf.getattr("error_type")?,
        slf.getattr("message")?.call_method0("strip")?
    );
    let context = slf.getattr("context")?;
    if context.is_truthy()? {
        msg.push_str(&format!(
            "; Context: {}",
            context
                .extract::<String>()?
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    let suggestion = slf.getattr("suggestion")?;
    if suggestion.is_truthy()? {
        msg.push_str(&format!(
            "; Suggestion: {}",
            suggestion.call_method0("strip")?
        ));
    }
    Ok(msg)
}

#[pyfunction]
fn might_contain_dag(_slf: &Obj<'_>, definition: &Obj<'_>, safe_mode: bool) -> bool {
    let _ = (definition, safe_mode);
    true
}
#[pyfunction]
fn unsupported(slf: &Obj<'_>, relpath: &str) -> PyResult<()> {
    let _ = relpath;
    Err(pyo3::exceptions::PyNotImplementedError::new_err(format!(
        "{} cannot resolve sibling resources",
        slf.get_type().name()?
    )))
}
#[pyfunction(signature=(*args,**kwargs))]
fn abstract_method(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) {
    let _ = (args, kwargs);
}
fn abstract_members(
    m: &Bound<'_, PyModule>,
    ns: &Bound<'_, PyDict>,
    names: &[&str],
) -> PyResult<()> {
    let py = m.py();
    for name in names {
        let f = py
            .import("functools")?
            .call_method1("partial", (wrap_pyfunction!(abstract_method, m)?,))?;
        let f = py.import("abc")?.call_method1("abstractmethod", (f,))?;
        ns.set_item(
            *name,
            if matches!(*name, "suffix" | "freshness_token") {
                py.import("builtins")?.call_method1("property", (f,))?
            } else {
                py.import("functools")?
                    .call_method1("partialmethod", (f,))?
            },
        )?;
    }
    Ok(())
}

fn install_definitions(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let abc = py.import("abc")?.getattr("ABC")?;
    let ns = methods!(m, read_text);
    ns.set_item(
        "sibling",
        py.import("functools")?
            .call_method1("partialmethod", (wrap_pyfunction!(unsupported, m)?,))?,
    )?;
    abstract_members(
        m,
        &ns,
        &[
            "freshness_token",
            "get_relative_loc",
            "read_bytes",
            "as_file",
            "__repr__",
        ],
    )?;
    let def = class(m, "DagDefinition", abc.clone(), &ns)?;
    let ns = methods!(m, import_context);
    abstract_members(m, &ns, &["suffix"])?;
    class(m, "FileDagDefinition", def, &ns)?;
    file_class(m, &methods!(m, read_bytes, sibling, as_file), false)?;
    let ns = methods!(m, might_contain_dag);
    abstract_members(
        m,
        &ns,
        &[
            "can_handle",
            "list_dag_definitions",
            "import_definition",
            "get_source_code",
        ],
    )?;
    let builtins = py.import("builtins")?;
    ns.set_item(
        "__class_getitem__",
        builtins.call_method1(
            "classmethod",
            (py.import("types")?.getattr("GenericAlias")?,),
        )?,
    )?;
    class(m, "AbstractDagImporter", abc, &ns)?;
    let object = builtins.getattr("object")?;
    let ns = methods!(m, format_message);
    ns.set_item("error_type", "import")?;
    for key in [
        "line_number",
        "column_number",
        "context",
        "suggestion",
        "stacktrace",
    ] {
        ns.set_item(key, py.None())?;
    }
    record(
        m,
        "DagImportError",
        object.clone(),
        &ns,
        &[
            "source_reference",
            "message",
            "error_type",
            "line_number",
            "column_number",
            "context",
            "suggestion",
            "stacktrace",
        ],
    )?;
    let ns = PyDict::new(py);
    ns.set_item("warning_type", "import")?;
    for key in ["line_number", "context"] {
        ns.set_item(key, py.None())?;
    }
    record(
        m,
        "DagImportWarning",
        object.clone(),
        &ns,
        &[
            "source_reference",
            "message",
            "warning_type",
            "line_number",
            "context",
        ],
    )?;
    record(
        m,
        "DagSourceCode",
        object.clone(),
        &PyDict::new(py),
        &["source_code", "language"],
    )?;
    let ns = PyDict::new(py);
    ns.set_item(
        "success",
        builtins.call_method1("property", (wrap_pyfunction!(success, m)?,))?,
    )?;
    ns.set_item("definition", py.None())?;
    let kw = PyDict::new(py);
    kw.set_item("default_factory", py.get_type::<PyList>())?;
    let fields = [
        "definition",
        "dags",
        "errors",
        "skipped_definitions",
        "warnings",
        "dependencies",
    ];
    for key in &fields[1..] {
        ns.set_item(
            *key,
            py.import("dataclasses")?
                .call_method("field", (), Some(&kw))?,
        )?;
    }
    record(m, "DagImportResult", object, &ns, &fields)?;
    Ok(())
}

pub(super) fn config_error(py: Python<'_>, msg: String) -> PyErr {
    match py
        .import("airflow.sdk.exceptions")
        .and_then(|m| m.call_method1("AirflowConfigException", (msg,)))
    {
        Ok(e) => PyErr::from_value(e),
        Err(e) => e,
    }
}

pub(super) struct Spec<'py> {
    path: Obj<'py>,
    kwargs: Bound<'py, PyDict>,
    pub extensions: Option<Vec<String>>,
    context: String,
}
pub(super) fn specs<'py>(configs: &Obj<'py>, context: &str) -> PyResult<Vec<Spec<'py>>> {
    let py = configs.py();
    if !configs.is_instance_of::<PyList>() {
        return Err(config_error(
            py,
            format!("Invalid importer configuration for {context}: expected a list of entries."),
        ));
    }
    let mut out = vec![];
    for item in configs.try_iter()? {
        let item = item?;
        let entry = if item.is_instance_of::<PyString>() {
            let d = PyDict::new(py);
            d.set_item("classpath", item)?;
            d
        } else {
            item.cast_into::<PyDict>().map_err(|_| {
                config_error(py, format!("Invalid importer configuration for {context}: each entry must be a dictionary or a classpath string."))
            })?
        };
        let path = entry.call_method1("get", ("classpath",))?;
        if !path.is_truthy()? {
            return Err(config_error(
                py,
                format!("Missing required 'classpath' in importer configuration for {context}."),
            ));
        }
        let kwargs = entry
            .call_method1("get", ("kwargs", PyDict::new(py)))?
            .cast_into::<PyDict>()
            .map_err(|_| {
            config_error(py, format!("Field 'kwargs' must be a dictionary in importer configuration for {context}."))
        })?;
        let exts = entry.call_method1("get", ("extensions",))?;
        let extensions = if exts.is_none() {
            None
        } else {
            if !exts.is_instance_of::<PyList>() || exts.extract::<Vec<String>>().is_err() {
                return Err(config_error(
                    py,
                    format!(
                        "Field 'extensions' must be a list of strings in importer configuration for {context}."
                    ),
                ));
            }
            Some(_normalize_extensions(&exts)?)
        };
        out.push(Spec {
            path,
            kwargs,
            extensions,
            context: context.into(),
        });
    }
    Ok(out)
}

impl<'py> Spec<'py> {
    pub fn build(&self) -> PyResult<Obj<'py>> {
        let py = self.path.py();
        let importer = crate::compat::objects::loader(py)?
            .call_method1("import_string", (&self.path,))
            .and_then(|cls| cls.call((), Some(&self.kwargs)))
            .map_err(|e| {
                if !e.is_instance_of::<PyException>(py) {
                    return e;
                }
                let err = config_error(
                    py,
                    format!(
                        "Failed to load DAG importer '{}' for {}: {}",
                        self.path,
                        self.context,
                        e.value(py)
                    ),
                );
                err.set_cause(py, Some(e));
                err
            })?;
        if !importer.is_instance(&base(py, "AbstractDagImporter")?)? {
            let t = importer.get_type();
            return Err(config_error(
                py,
                format!(
                    "Configured DAG importer {}.{} for {} must inherit from AbstractDagImporter.",
                    t.getattr("__module__")?,
                    t.getattr("__qualname__")?,
                    self.context
                ),
            ));
        }
        if let Some(exts) = &self.extensions {
            set_extensions(&importer, exts)?;
        }
        Ok(importer)
    }
}

fn set_extensions(importer: &Obj<'_>, exts: &[String]) -> PyResult<()> {
    let py = importer.py();
    if importer.hasattr("supported_extensions")?
        && let Err(e) = importer.setattr("supported_extensions", exts.to_vec())
        && !e.is_instance_of::<PyAttributeError>(py)
        && !e.is_instance_of::<PyTypeError>(py)
    {
        return Err(e);
    }
    Ok(())
}

// Routes are either live importers or deferred specs shared across extensions.
#[pyclass]
struct Pending {
    path: Py<PyAny>,
    kwargs: Py<PyDict>,
    extensions: Vec<String>,
    context: String,
}
#[pyfunction(signature=(slf,register_defaults=true))]
fn __init__(slf: &Obj<'_>, register_defaults: bool) -> PyResult<()> {
    let py = slf.py();
    slf.setattr("_routes", PyDict::new(py))?;
    slf.setattr("_ordered", PyList::empty(py))?;
    slf.setattr("coordinator_importer_error", py.None())?;
    slf.setattr("_coordinator_type", py.None())?;
    if register_defaults {
        slf.call_method1(
            "register",
            (py.import(PYTHON)?.getattr("PythonDagImporter")?.call0()?,),
        )?;
        slf.call_method1(
            "register",
            (py.import(ZIP)?.getattr("ZipImporter")?.call0()?,),
        )?;
    }
    Ok(())
}

fn install_route(slf: &Obj<'_>, ext: &str, owner: &Obj<'_>) -> PyResult<()> {
    let routes = slf.getattr("_routes")?;
    let ordered = slf.getattr("_ordered")?;
    let old = routes.call_method1("get", (ext,))?;
    routes.set_item(ext, owner)?;
    if !old.is_none() {
        let label = |o: &Obj<'_>| -> PyResult<String> {
            if let Ok(p) = o.extract::<PyRef<Pending>>() {
                Ok(p.path.bind(o.py()).to_string())
            } else {
                Ok(o.get_type().name()?.to_string())
            }
        };
        slf.py()
            .import("logging")?
            .call_method1("getLogger", (BASE,))?
            .call_method1(
                "warning",
                (
                    "Extension '%s' already registered by %s, overriding with %s",
                    ext,
                    label(&old)?,
                    label(owner)?,
                ),
            )?;
        if ordered.contains(&old)? && !routes.call_method0("values")?.contains(&old)? {
            ordered.call_method1("remove", (old,))?;
        }
    }
    Ok(())
}
fn remember(slf: &Obj<'_>, importer: &Obj<'_>) -> PyResult<()> {
    let ordered = slf.getattr("_ordered")?;
    if !ordered.contains(importer)? {
        ordered.call_method1("append", (importer,))?;
    }
    Ok(())
}

#[pyfunction(signature=(slf,importer,extensions=None))]
fn register(slf: &Obj<'_>, importer: &Obj<'_>, extensions: Option<&Obj<'_>>) -> PyResult<()> {
    let exts = match extensions {
        Some(e) => _normalize_extensions(e)?,
        None => {
            let e = slf.py().import("builtins")?.call_method1(
                "getattr",
                (importer, "supported_extensions", slf.py().None()),
            )?;
            if e.is_none() {
                vec![]
            } else if e.is_callable() {
                _normalize_extensions(&e.call0()?)?
            } else {
                _normalize_extensions(&e)?
            }
        }
    };
    if !exts.is_empty() {
        set_extensions(importer, &exts)?;
    }
    for ext in exts {
        install_route(slf, &ext, importer)?;
    }
    remember(slf, importer)
}

#[pyfunction]
fn register_specs(slf: &Obj<'_>, configs: &Obj<'_>, context: &str) -> PyResult<()> {
    for spec in specs(configs, context)? {
        if let Some(extensions) = spec.extensions {
            let p = Bound::new(
                slf.py(),
                Pending {
                    path: spec.path.unbind(),
                    kwargs: spec.kwargs.unbind(),
                    context: spec.context,
                    extensions: extensions.clone(),
                },
            )?;
            for ext in extensions {
                install_route(slf, &ext, &p)?;
            }
        } else {
            slf.call_method1("register", (spec.build()?,))?;
        }
    }
    Ok(())
}

fn resolve<'py>(slf: &Obj<'py>, route: Obj<'py>) -> PyResult<Obj<'py>> {
    let py = slf.py();
    let Ok(p) = route.extract::<PyRef<Pending>>() else {
        return Ok(route);
    };
    let spec = Spec {
        path: p.path.bind(py).clone(),
        kwargs: p.kwargs.bind(py).clone(),
        context: p.context.clone(),
        extensions: Some(p.extensions.clone()),
    };
    let importer = spec.build()?;
    let routes = slf.getattr("_routes")?;
    for ext in &p.extensions {
        if routes.get_item(ext)?.is(&route) {
            routes.set_item(ext, &importer)?;
        }
    }
    remember(slf, &importer)?;
    Ok(importer)
}
#[pyfunction]
fn warm_importers(slf: &Obj<'_>) -> PyResult<()> {
    for route in slf.getattr("_routes")?.call_method0("values")?.try_iter()? {
        resolve(slf, route?)?;
    }
    Ok(())
}
#[pyfunction]
fn supported_extensions<'py>(slf: &Obj<'py>) -> PyResult<Obj<'py>> {
    slf.py()
        .import("builtins")?
        .call_method1("sorted", (slf.getattr("_routes")?,))
}
fn lookup<'py>(slf: &Obj<'py>, definition: &Obj<'py>) -> PyResult<Obj<'py>> {
    let route = slf
        .getattr("_routes")?
        .call_method1("get", (get_file_suffix(definition)?,))?;
    Ok(crate::local_dags::select_importer(
        (!route.is_none()).then_some(route),
        || slf.getattr("_ordered")?.extract::<Vec<Obj<'py>>>(),
        |i| i.call_method1("can_handle", (definition,))?.is_truthy(),
    )?
    .unwrap_or_else(|| slf.py().None().into_bound(slf.py())))
}
#[pyfunction]
fn get_importer<'py>(slf: &Obj<'py>, definition: &Obj<'py>) -> PyResult<Obj<'py>> {
    resolve(slf, lookup(slf, definition)?)
}
#[pyfunction]
fn can_handle(slf: &Obj<'_>, definition: &Obj<'_>) -> PyResult<bool> {
    Ok(!lookup(slf, definition)?.is_none())
}

#[pyfunction(signature=(slf,bundle,*,safe_mode=true))]
fn list_dag_definitions<'py>(
    slf: &Obj<'py>,
    bundle: &Obj<'py>,
    safe_mode: bool,
) -> PyResult<Obj<'py>> {
    warm_importers(slf)?;
    let py = slf.py();
    // A provider may yield definitions as it discovers them. Do not exhaust
    // it (or start the next importer) before handing each item to DagBag.
    let list = py.import("functools")?.call_method1(
        "partial",
        (wrap_pyfunction!(list_from, py)?, slf, bundle, safe_mode),
    )?;
    let listings = py
        .import("builtins")?
        .call_method1("map", (list, slf.getattr("_ordered")?))?;
    py.import("itertools")?
        .getattr("chain")?
        .call_method1("from_iterable", (listings,))
}

#[pyfunction]
fn list_from<'py>(
    registry: &Obj<'py>,
    bundle: &Obj<'py>,
    safe_mode: bool,
    importer: &Obj<'py>,
) -> PyResult<Obj<'py>> {
    let py = registry.py();
    let kw = PyDict::new(py);
    kw.set_item("safe_mode", safe_mode)?;
    let items = importer.call_method("list_dag_definitions", (bundle,), Some(&kw))?;
    let pair = py.import("functools")?.call_method1(
        "partial",
        (
            wrap_pyfunction!(pair_definition, py)?,
            registry.getattr("_routes")?,
            importer,
        ),
    )?;
    let builtins = py.import("builtins")?;
    let pairs = builtins.call_method1("map", (pair, items))?;
    builtins.call_method1("filter", (py.None(), pairs))
}

#[pyfunction]
fn pair_definition<'py>(
    routes: &Obj<'py>,
    importer: &Obj<'py>,
    item: &Obj<'py>,
) -> PyResult<Option<(Obj<'py>, Obj<'py>)>> {
    if item.is_instance(&base(item.py(), "FilesystemDagDefinition")?)?
        && !routes
            .call_method1("get", (item.getattr("suffix")?, importer))?
            .is(importer)
    {
        return Ok(None);
    }
    Ok(Some((importer.clone(), item.clone())))
}
#[pyclass]
struct NodeDagImporter;

#[pymethods]
impl NodeDagImporter {
    #[getter]
    fn supported_extensions(&self) -> Vec<&'static str> {
        vec![".mjs"]
    }

    fn can_handle(&self, definition: &Obj<'_>) -> PyResult<bool> {
        Ok(crate::dag_discovery::node_artifact(
            definition.str()?.to_str()?,
        ))
    }

    #[pyo3(signature=(bundle, *, safe_mode=true))]
    fn list_dag_definitions<'py>(&self, bundle: &Obj<'py>, safe_mode: bool) -> PyResult<Obj<'py>> {
        // Packed artifacts always require the layout prefix, even outside safe mode.
        let _ = safe_mode;
        let py = bundle.py();
        let found = PyList::empty(py);
        let extensions = PyList::new(py, self.supported_extensions())?;
        for item in find_file_dag_definitions(&bundle.getattr("path")?, &extensions)?.try_iter()? {
            let item = item?;
            let path = item.getattr("path")?;
            if self.can_handle(&path)?
                && crate::dag_discovery::packed_node_bundle(&path.extract::<PathBuf>()?)
            {
                found.append(item)?;
            }
        }
        found.call_method0("__iter__")
    }

    fn import_definition<'py>(
        &self,
        definition: &Obj<'py>,
        bundle: &Obj<'py>,
    ) -> PyResult<Obj<'py>> {
        let _ = bundle;
        let py = definition.py();
        let result = base(py, "DagImportResult")?.call1((definition,))?;
        let error = base(py, "DagImportError")?
            .call1((definition.repr()?, "Native DAGs require the DAG processor"))?;
        result.getattr("errors")?.call_method1("append", (error,))?;
        Ok(result)
    }
}

fn register_coordinators(registry: &Obj<'_>) -> PyResult<()> {
    use super::super::coordinators::node::NodeCoordinator;
    let py = registry.py();
    let specs = conf(py)?.call_method1("getjson", ("sdk", "coordinators"))?;
    if !specs.is_truthy()? {
        return Ok(());
    }
    let mut node = false;
    for spec in specs.cast::<PyDict>()?.values() {
        let path = spec.get_item("classpath")?;
        match crate::compat::objects::loader(py)?.call_method1("import_string", (&path,)) {
            Ok(class) => {
                if let Ok(ty) = class.cast::<PyType>() {
                    node |= ty.is_subclass_of::<NodeCoordinator>()?;
                } else {
                    py.import("logging")?
                        .call_method1("warning", ("Coordinator %s is not a class", path))?;
                }
            }
            Err(e) if e.is_instance_of::<PyException>(py) => {
                py.import("logging")?.call_method1(
                    "warning",
                    ("Cannot import coordinator %s: %s", path, e.value(py)),
                )?;
            }
            Err(e) => return Err(e),
        }
    }
    if node {
        registry.setattr("_coordinator_type", py.get_type::<NodeDagImporter>())?;
        registry.call_method1("register", (Py::new(py, NodeDagImporter)?,))?;
    }
    Ok(())
}

#[pyfunction(signature=(cls,bundle_name=None))]
fn from_config<'py>(cls: &Obj<'py>, bundle_name: Option<&str>) -> PyResult<Obj<'py>> {
    let py = cls.py();
    let registry = cls.call0()?;
    let bundle_name = bundle_name.filter(|s| !s.is_empty());
    if let Some(name) = bundle_name
        && let Err(e) = register_coordinators(&registry)
    {
        if !e.is_instance_of::<PyException>(py) {
            return Err(e);
        }
        py.import("logging")?.call_method1(
            "warning",
            ("Cannot load coordinators for %s: %s", name, e.value(py)),
        )?;
    }
    let kw = PyDict::new(py);
    kw.set_item("fallback", py.None())?;
    let config = |key: &str| conf(py)?.call_method("getjson", ("dag_processor", key), Some(&kw));
    let global = config("dag_importer_configs")?;
    if global.is_truthy()? {
        if !global.is_instance_of::<PyList>() {
            return Err(config_error(
                py,
                format!(
                    "Section `dag_processor` key `dag_importer_configs` must be a list but got {}",
                    global.get_type().name()?
                ),
            ));
        }
        registry.call_method1("register_specs", (global, "global configuration"))?;
    }
    if let Some(name) = bundle_name
        && let Ok(bundles) = config("dag_bundle_config_list")?.cast_into::<PyList>()
    {
        for item in bundles.iter() {
            if item.is_instance_of::<PyDict>() && item.call_method1("get", ("name",))?.eq(name)? {
                let configs = item.call_method1("get", ("importers",))?;
                if configs.is_truthy()? {
                    registry
                        .call_method1("register_specs", (configs, format!("bundle '{name}'")))?;
                }
                break;
            }
        }
    }
    Ok(registry)
}
#[pyfunction(signature=(bundle_name=None))]
fn get_importer_registry<'py>(py: Python<'py>, bundle_name: Option<&str>) -> PyResult<Obj<'py>> {
    base(py, "DagImporterRegistry")?.call_method1("from_config", (bundle_name,))
}
#[pyfunction]
fn reset_importer_registry(py: Python<'_>) -> PyResult<()> {
    base(py, "get_importer_registry")?.call_method0("cache_clear")?;
    Ok(())
}
fn install_registry(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let ns = methods!(
        m,
        __init__,
        register,
        register_specs,
        warm_importers,
        supported_extensions,
        get_importer,
        can_handle,
        list_dag_definitions
    );
    let builtins = py.import("builtins")?;
    ns.set_item(
        "from_config",
        builtins.call_method1("classmethod", (wrap_pyfunction!(from_config, m)?,))?,
    )?;
    ns.set_item(
        "reset",
        builtins.call_method1(
            "staticmethod",
            (wrap_pyfunction!(reset_importer_registry, m)?,),
        )?,
    )?;
    class(m, "DagImporterRegistry", builtins.getattr("object")?, &ns)?;
    m.add(
        "get_importer_registry",
        py.import("functools")?
            .call_method1("cache", (wrap_pyfunction!(get_importer_registry, m)?,))?,
    )?;
    m.add_function(wrap_pyfunction!(reset_importer_registry, m)?)
}
