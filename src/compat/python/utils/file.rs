use pyo3::prelude::*;

#[pyfunction]
fn get_unique_dag_module_name(file_path: &Bound<'_, PyAny>) -> PyResult<String> {
    let path = file_path
        .cast::<pyo3::types::PyString>()
        .map_err(|_| pyo3::exceptions::PyValueError::new_err("Expected a string DAG file path"))?;
    Ok(crate::local_dags::dag_module_name(path.to_str()?))
}

pub(crate) fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, "airflow.utils.file")?;
    m.add_function(wrap_pyfunction!(get_unique_dag_module_name, &m)?)?;
    Ok(m)
}
