use super::*;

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

pub(super) fn install(m: &Bound<'_, PyModule>) -> PyResult<()> {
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
