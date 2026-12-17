use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyTuple, PyType};

use crate::compat::python::sdk::definitions::partition_mappers::base as partition_mapper;

pub const MODULE_PATH: &str = "airflow.sdk.definitions.partition_mappers.identity";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn _to_downstream(_instance: &Bound<'_, PyAny>, key: Py<PyAny>) -> Py<PyAny> {
    key
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let base = py
        .import(partition_mapper::MODULE_PATH)?
        .getattr("PartitionMapper")?;
    module.add("PartitionMapper", &base)?;

    // The identity mapping keeps the key object unchanged.
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__doc__", "Partition mapper that does not change the key.")?;
    namespace.set_item(
        "to_downstream",
        py.import("functools")?
            .getattr("partialmethod")?
            .call1((wrap_pyfunction!(_to_downstream, module)?,))?,
    )?;
    let bases = PyTuple::new(py, [&base])?;
    let identity_mapper = py
        .get_type::<PyType>()
        .call1(("IdentityMapper", bases, namespace))?;
    module.add("IdentityMapper", identity_mapper)?;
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
