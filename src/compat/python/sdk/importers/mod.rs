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

mod base;
use base::{
    _normalize_extensions, find_file_dag_definitions, get_file_suffix, handles_suffix,
    prefer_source,
};
mod definitions;
mod python_importer;
mod registry;
mod zip_importer;

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    match m.name()?.to_str()? {
        PACKAGE => install_package(m),
        BASE => base::install(m),
        PYTHON => python_importer::install(m),
        _ => zip_importer::install(m),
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
