use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PyTuple, PyType};

use crate::compat::python::sdk::definitions::partition_mappers::base as partition_mapper;

pub const MODULE_PATH: &str = "airflow.sdk.definitions.partition_mappers.product";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
#[pyo3(signature = (instance, mapper0, mapper1, /, *mappers, delimiter="|", max_downstream_keys = None))]
fn _product_init(
    instance: &Bound<'_, PyAny>,
    mapper0: &Bound<'_, PyAny>,
    mapper1: &Bound<'_, PyAny>,
    mappers: &Bound<'_, PyTuple>,
    delimiter: &str,
    max_downstream_keys: Option<Bound<'_, PyAny>>,
) -> PyResult<()> {
    let py = instance.py();
    let mut chain = Vec::with_capacity(2 + mappers.len());
    chain.push(mapper0.clone());
    chain.push(mapper1.clone());
    chain.extend(mappers.iter());
    let kwargs = PyDict::new(py);
    kwargs.set_item("delimiter", delimiter)?;
    kwargs.set_item("mappers", PyList::new(py, chain)?)?;
    kwargs.set_item(
        "max_downstream_keys",
        max_downstream_keys.unwrap_or_else(|| py.None().into_bound(py)),
    )?;
    instance.call_method("__attrs_init__", (), Some(&kwargs))?;
    Ok(())
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let base = py
        .import(partition_mapper::MODULE_PATH)?
        .getattr("PartitionMapper")?;
    module.add("PartitionMapper", &base)?;

    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item(
        "__doc__",
        "Partition mapper that applies multiple mappers to form a composite key.",
    )?;
    let values = PyDict::new(py);
    values.set_item("mappers", "list[PartitionMapper]")?;
    values.set_item("delimiter", "str")?;
    namespace.set_item("__annotations__", values)?;
    namespace.set_item(
        "__init__",
        py.import("functools")?
            .getattr("partialmethod")?
            .call1((wrap_pyfunction!(_product_init, module)?,))?,
    )?;
    let bases = PyTuple::new(py, [&base])?;
    let chain_mapper = py
        .get_type::<PyType>()
        .call1(("ProductMapper", bases, namespace))?;
    let options = PyDict::new(py);
    options.set_item("init", false)?;
    let chain_mapper = py
        .import("attrs")?
        .getattr("define")?
        .call((chain_mapper,), Some(&options))?;
    module.add("ProductMapper", chain_mapper)?;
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
