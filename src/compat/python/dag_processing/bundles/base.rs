use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};
use std::path::PathBuf;

const MODULE: &str = "airflow.dag_processing.bundles.base";
type Obj<'py> = Bound<'py, PyAny>;

pub(crate) fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE)?;
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
    Ok(m)
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let abc = py.import("abc")?;
    let functools = py.import("functools")?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE)?;
    ns.set_item("supports_versioning", false)?;
    ns.set_item("is_initialized", false)?;
    ns.set_item("_locked", false)?;
    for f in [
        wrap_pyfunction!(__init__, m)?,
        wrap_pyfunction!(initialize, m)?,
        wrap_pyfunction!(view_url_template, m)?,
        wrap_pyfunction!(lock, m)?,
    ] {
        ns.set_item(
            f.getattr("__name__")?,
            functools.call_method1("partialmethod", (f,))?,
        )?;
    }
    for name in ["path", "get_current_version", "refresh"] {
        let f = functools.call_method1("partial", (wrap_pyfunction!(abstract_member, m)?,))?;
        let f = abc.call_method1("abstractmethod", (f,))?;
        ns.set_item(
            name,
            if name == "path" {
                py.import("builtins")?.call_method1("property", (f,))?
            } else {
                functools.call_method1("partialmethod", (f,))?
            },
        )?;
    }
    m.add(
        "BaseDagBundle",
        abc.call_method1("ABCMeta", ("BaseDagBundle", (abc.getattr("ABC")?,), ns))?,
    )?;
    let fields = PyList::empty(py);
    fields.append(("version", "str"))?;
    fields.append(("data", "dict | None", py.None()))?;
    let options = PyDict::new(py);
    options.set_item("frozen", true)?;
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE)?;
    options.set_item("namespace", namespace)?;
    m.add(
        "BundleVersion",
        py.import("dataclasses")?.call_method(
            "make_dataclass",
            ("BundleVersion", fields),
            Some(&options),
        )?,
    )
}

#[pyfunction]
fn abstract_member(_slf: &Obj<'_>) {}

#[pyfunction(signature=(slf,*,name,refresh_interval=None,version=None,version_data=None,view_url_template=None))]
fn __init__(
    slf: &Obj<'_>,
    name: &str,
    refresh_interval: Option<i64>,
    version: Option<&str>,
    version_data: Option<&Obj<'_>>,
    view_url_template: Option<&str>,
) -> PyResult<()> {
    let py = slf.py();
    let conf = py.import("airflow.configuration")?.getattr("conf")?;
    let interval = match refresh_interval {
        Some(seconds) => seconds,
        None => conf
            .call_method1("getint", ("dag_processor", "refresh_interval"))?
            .extract()?,
    };
    slf.setattr("name", name)?;
    slf.setattr("version", version)?;
    slf.setattr("version_data", version_data)?;
    slf.setattr("refresh_interval", interval)?;
    slf.setattr("_view_url_template", view_url_template)?;
    let options = PyDict::new(py);
    options.set_item("fallback", py.None())?;
    let configured = conf.call_method(
        "get",
        ("dag_processor", "dag_bundle_storage_path"),
        Some(&options),
    )?;
    let root = if configured.is_truthy()? {
        configured.extract::<PathBuf>()?
    } else {
        py.import("tempfile")?
            .call_method0("gettempdir")?
            .extract::<PathBuf>()?
            .join("airflow/dag_bundles")
    };
    let base = py
        .import("pathlib")?
        .call_method1("Path", (root.join(name),))?;
    slf.setattr(
        "versions_dir",
        base.call_method1("joinpath", ("versions",))?,
    )?;
    slf.setattr("base_dir", base)?;
    slf.setattr(
        "_lock_path",
        root.join("_locks").join(format!("{name}.lock")),
    )
}

#[pyfunction]
fn initialize(slf: &Obj<'_>) -> PyResult<()> {
    slf.setattr("is_initialized", true)?;
    let path = slf.getattr("path")?;
    if !path.call_method0("exists")?.is_truthy()? {
        slf.py().import("logging")?.call_method1(
            "warning",
            (
                "Bundle %s path does not exist: %s",
                slf.getattr("name")?,
                path,
            ),
        )?;
    }
    Ok(())
}

#[pyfunction]
fn view_url_template<'py>(slf: &Obj<'py>) -> PyResult<Obj<'py>> {
    slf.getattr("_view_url_template")
}

#[pyfunction]
fn lock(slf: &Obj<'_>) -> BundleLock {
    BundleLock {
        bundle: slf.clone().unbind(),
        file: None,
    }
}

#[pyclass]
struct BundleLock {
    bundle: Py<PyAny>,
    file: Option<std::fs::File>,
}

#[pymethods]
impl BundleLock {
    fn __enter__(&mut self, py: Python<'_>) -> PyResult<()> {
        let bundle = self.bundle.bind(py);
        if !bundle.getattr("_locked")?.is_truthy()? {
            let path = bundle.getattr("_lock_path")?.extract::<PathBuf>()?;
            self.file = Some(py.detach(|| crate::local_dags::lock_bundle(&path))?);
            bundle.setattr("_locked", true)?;
        }
        Ok(())
    }
    fn __exit__(
        &mut self,
        py: Python<'_>,
        _ty: &Obj<'_>,
        _value: &Obj<'_>,
        _trace: &Obj<'_>,
    ) -> PyResult<()> {
        if self.file.take().is_some() {
            self.bundle.bind(py).setattr("_locked", false)?;
        }
        Ok(())
    }
}
