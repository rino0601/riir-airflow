use pyo3::exceptions::{PyAttributeError, PyException, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PySet, PyString, PyTuple, PyType};

type Obj<'py> = Bound<'py, PyAny>;
const PACKAGE: &str = "airflow.sdk.importers";
const BASE: &str = "airflow.sdk.importers.base";
const PYTHON: &str = "airflow.sdk.importers.python_importer";
const ZIP: &str = "airflow.sdk.importers.zip_importer";

// The package initializer re-exports all three modules. Keep a preloaded
// hierarchy intact, including any third-party subclasses.
pub fn register_group(modules: &Bound<'_, PyDict>, loaded: &Obj<'_>) -> PyResult<()> {
    let py = modules.py();
    if loaded.contains(PACKAGE)? {
        return Ok(());
    }
    static GROUP: PyOnceLock<Vec<Py<PyModule>>> = PyOnceLock::new();
    for m in GROUP.get_or_try_init(py, || {
        let mut group = vec![];
        for path in [PACKAGE, BASE, PYTHON, ZIP] {
            let m = PyModule::new(py, path)?;
            if path == PACKAGE {
                m.add("__path__", PyList::empty(py))?;
            }
            m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
            group.push(m.unbind());
        }
        Ok::<_, PyErr>(group)
    })? {
        modules.set_item(m.bind(py).name()?, m)?;
    }
    Ok(())
}

fn base<'py>(py: Python<'py>, name: &str) -> PyResult<Obj<'py>> {
    py.import(BASE)?.getattr(name)
}
fn conf(py: Python<'_>) -> PyResult<Obj<'_>> {
    py.import("airflow.sdk.configuration")?.getattr("conf")
}
fn class<'py>(
    m: &Bound<'py, PyModule>,
    name: &str,
    parent: Obj<'py>,
    ns: &Bound<'py, PyDict>,
) -> PyResult<Obj<'py>> {
    ns.set_item("__module__", m.name()?)?;
    let cls = m.py().get_type::<PyType>().call1((name, (parent,), ns))?;
    m.add(name, &cls)?;
    Ok(cls)
}

macro_rules! methods {
    ($m:expr, $($f:ident),* $(,)?) => {{
        let ns = PyDict::new($m.py());
        let bind = $m.py().import("functools")?.getattr("partialmethod")?;
        $(ns.set_item(stringify!($f), bind.call1((wrap_pyfunction!($f, $m)?,))?)?;)*
        ns
    }};
}

mod definitions;
mod python;
mod registry;
mod zip;

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    match m.name()?.to_str()? {
        PACKAGE => install_package(m),
        BASE => {
            definitions::install(m)?;
            registry::install(m)?;
            m.add_function(wrap_pyfunction!(get_file_suffix, m)?)?;
            m.add_function(wrap_pyfunction!(_normalize_extensions, m)?)?;
            m.add_function(wrap_pyfunction!(find_file_dag_definitions, m)?)
        }
        PYTHON => python::install(m),
        _ => zip::install(m),
    }
}

fn install_package(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let base = &py.import(BASE)?;
    let python_importer = &py.import(PYTHON)?;
    let zip_importer = &py.import(ZIP)?;
    let exports = [
        (base, "AbstractDagImporter"),
        (base, "DagDefinition"),
        (base, "DagImportError"),
        (base, "DagImportResult"),
        (base, "DagImportWarning"),
        (base, "DagImporterRegistry"),
        (base, "DagSourceCode"),
        (base, "FileDagDefinition"),
        (base, "FilesystemDagDefinition"),
        (python_importer, "PythonDagImporter"),
        (zip_importer, "ZipImporter"),
        (zip_importer, "ZipMemberDagDefinition"),
        (base, "find_file_dag_definitions"),
        (base, "get_file_suffix"),
        (base, "get_importer_registry"),
        (base, "reset_importer_registry"),
    ];
    let names = PyList::empty(py);
    for (module, name) in exports {
        m.add(name, module.getattr(name)?)?;
        names.append(name)?;
    }
    m.add("__all__", names)
}

#[pyfunction]
fn get_file_suffix<'py>(definition: &Obj<'py>) -> PyResult<Obj<'py>> {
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
fn _normalize_extensions(extensions: &Obj<'_>) -> PyResult<Vec<String>> {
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
fn handles_suffix(slf: &Obj<'_>, definition: &Obj<'_>) -> PyResult<bool> {
    let suffix = get_file_suffix(definition)?;
    Ok(suffix.is_truthy()? && slf.getattr("supported_extensions")?.contains(suffix)?)
}

#[pyfunction]
fn find_file_dag_definitions<'py>(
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
fn prefer_source<'py>(py: Python<'py>, files: Vec<Obj<'py>>) -> PyResult<Vec<Obj<'py>>> {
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

fn discovery_error<'py>(
    def: &Obj<'py>,
    root: &Obj<'py>,
    what: &str,
    err: PyErr,
) -> PyResult<Obj<'py>> {
    let py = def.py();
    if !err.is_instance_of::<PyException>(py) {
        return Err(err);
    }
    let kind = if what == "Dag file" {
        "read_error"
    } else {
        "zip_read_error"
    };
    base(py, "DagImportError")?.call1((
        def.call_method1("get_relative_loc", (root,))?,
        format!("Failed to read {what}: {}", err.value(py)),
        kind,
    ))
}

fn within<'py, T>(cm: &Obj<'py>, f: impl FnOnce(Obj<'py>) -> PyResult<T>) -> PyResult<T> {
    let py = cm.py();
    let result = f(cm.call_method0("__enter__")?);
    match &result {
        Ok(_) => cm.call_method1("__exit__", (py.None(), py.None(), py.None()))?,
        Err(e) => cm.call_method1("__exit__", (e.get_type(py), e.value(py), e.traceback(py)))?,
    };
    result
}
