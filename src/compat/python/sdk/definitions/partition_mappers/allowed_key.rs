use pyo3::prelude::*;
use pyo3::types::{PyDict, PyType};
pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, "airflow.sdk.definitions.partition_mappers.allowed_key")?;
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
    ns.set_item(
        "__annotations__",
        [("allowed_keys", "list[str]")]
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>(),
    )?;
    define("AllowedKeyMapper", ns)
}
