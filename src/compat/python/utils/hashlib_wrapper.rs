use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};

#[pyfunction(signature=(*args), text_signature="(string=b'', /)")]
fn md5<'py>(py: Python<'py>, args: &Bound<'py, PyTuple>) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = PyDict::new(py);
    kwargs.set_item("usedforsecurity", false)?;
    py.import("hashlib")?
        .getattr("md5")?
        .call(args, Some(&kwargs))
}

pub(crate) fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, "airflow.utils.hashlib_wrapper")?;
    m.add_function(wrap_pyfunction!(md5, &m)?)?;
    Ok(m)
}
