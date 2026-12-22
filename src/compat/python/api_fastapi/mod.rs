pub(crate) mod auth;

use pyo3::prelude::*;

pub(crate) fn start_runtime(py: Python<'_>, mount: &str) -> PyResult<Option<Py<PyAny>>> {
    let metadata = py.import("importlib.metadata")?;
    if let Err(error) = metadata.call_method1("distribution", ("apache-airflow",)) {
        if error.matches(py, metadata.getattr("PackageNotFoundError")?)? {
            return Ok(None);
        }
        return Err(error);
    }

    let runtime = py
        .import("riir_airflow._core.compat_app")?
        .call_method1("start_compat_runtime", (mount,))?;
    Ok(Some(runtime.unbind()))
}
