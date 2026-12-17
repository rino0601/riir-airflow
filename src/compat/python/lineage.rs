use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::PyDict;

pub const MODULE_PATH: &str = "airflow.lineage";

const HOOK_PATH: &str = "airflow.lineage.hook";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let resolve = py
        .import("airflow.utils.deprecation_tools")?
        .getattr("getattr_with_deprecation")?;
    let partial = py.import("functools")?.getattr("partial")?;
    let overrides = PyDict::new(py);

    let package_redirects = PyDict::new(py);
    package_redirects.set_item("hook", crate::compat::python::sdk::lineage::MODULE_PATH)?;
    module.setattr(
        "__getattr__",
        partial.call1((&resolve, package_redirects, MODULE_PATH, &overrides, ""))?,
    )?;

    // Keep the virtual submodule off the package namespace: attribute access
    // to airflow.lineage.hook redirects to the SDK module with a warning.
    let hook = PyModule::new(py, HOOK_PATH)?;
    let hook_redirects = PyDict::new(py);
    hook_redirects.set_item("*", crate::compat::python::sdk::lineage::MODULE_PATH)?;
    hook.setattr(
        "__getattr__",
        partial.call1((&resolve, hook_redirects, HOOK_PATH, &overrides, ""))?,
    )?;
    py.import("sys")?
        .getattr("modules")?
        .call_method1("setdefault", (HOOK_PATH, hook))?;
    Ok(())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || {
            let module = PyModule::new(py, MODULE_PATH)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            Ok::<_, PyErr>(module.unbind())
        })?
        .bind(py)
        .clone())
}
