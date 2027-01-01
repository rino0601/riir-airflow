use pyo3::prelude::*;
use pyo3::types::{PyDict, PyType};
pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, "airflow.sdk.definitions.partition_mappers.fixed_key")?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let base = py
        .import("airflow.sdk.definitions.partition_mappers.base")?
        .getattr("PartitionMapper")?;
    let attrs = py.import("attrs")?;
    let define = |name: &str, ns: Bound<'_, PyDict>| -> PyResult<()> {
        ns.set_item("__module__", module.name()?)?;
        let ty = py.get_type::<PyType>().call1((name, (&base,), ns))?;
        module.add(name, attrs.call_method1("define", (ty,))?)
    };
    let ns = PyDict::new(py);
    let annotations = PyDict::new(py);
    annotations.set_item("downstream_key", "str")?;
    ns.set_item("__annotations__", annotations)?;
    let options = PyDict::new(py);
    options.set_item("validator", wrap_pyfunction!(validate, module)?)?;
    ns.set_item(
        "downstream_key",
        attrs.call_method("field", (), Some(&options))?,
    )?;
    ns.set_item(
        "to_downstream",
        py.import("functools")?
            .call_method1("partialmethod", (wrap_pyfunction!(to_downstream, module)?,))?,
    )?;
    define("FixedKeyMapper", ns)
}
#[pyfunction]
fn validate(
    _instance: &Bound<'_, PyAny>,
    _attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    if value.extract::<String>().is_ok_and(|s| !s.is_empty()) {
        Ok(())
    } else {
        Err(pyo3::exceptions::PyValueError::new_err(
            "Expected a non-empty partition key",
        ))
    }
}
#[pyfunction]
fn to_downstream<'py>(
    instance: &Bound<'py, PyAny>,
    _key: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    instance.getattr("downstream_key")
}
