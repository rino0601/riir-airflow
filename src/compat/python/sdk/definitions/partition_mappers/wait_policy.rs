use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.partition_mappers.wait_policy";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn validate_n(
    _instance: &Bound<'_, PyAny>,
    _attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    if value.eq(0)? {
        return Err(PyValueError::new_err(concat!(
            "MinimumCount(0) is degenerate: n=0 would always fire, even on empty windows. ",
            "Use WaitForAll() to require every key, or MinimumCount(n) with n != 0."
        )));
    }
    Ok(())
}

fn class_namespace<'py>(py: Python<'py>, doc: &str) -> PyResult<Bound<'py, PyDict>> {
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__doc__", doc)?;
    Ok(namespace)
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let class = py.import("builtins")?.getattr("type")?;
    let attrs = py.import("attrs")?;
    let options = PyDict::new(py);
    options.set_item("frozen", true)?;
    let define_frozen = attrs.getattr("define")?.call((), Some(&options))?;

    let policy = class.call1((
        "WaitPolicy",
        (),
        class_namespace(
            py,
            "Author-facing policy for when a partitioned Dag run should fire.\n\n\
             Declare a policy using WaitForAll or MinimumCount. The scheduler evaluates it\n\
             through the corresponding Airflow core type.",
        )?,
    ))?;
    let bases = PyTuple::new(py, [&policy])?;
    let all = class.call1((
        "WaitForAll",
        &bases,
        class_namespace(
            py,
            "Fires only when every expected upstream key has arrived.\n\n\
             An empty window satisfies this policy.",
        )?,
    ))?;

    let minimum_namespace = class_namespace(
        py,
        "Fires once a minimum number of upstream keys have arrived.\n\n\
         A positive n requires at least n matches. A negative n allows at most -n keys\n\
         to be missing and requires at least max(0, expected + n) matches.\n\
         Zero is invalid because it would fire even on empty windows.",
    )?;
    let annotations = PyDict::new(py);
    annotations.set_item("n", "int")?;
    minimum_namespace.set_item("__annotations__", annotations)?;
    let field_options = PyDict::new(py);
    field_options.set_item("validator", wrap_pyfunction!(validate_n, module)?)?;
    minimum_namespace.set_item("n", attrs.getattr("field")?.call((), Some(&field_options))?)?;
    let minimum = class.call1(("MinimumCount", &bases, minimum_namespace))?;

    module.add("WaitPolicy", policy)?;
    module.add("WaitForAll", define_frozen.call1((all,))?)?;
    module.add("MinimumCount", define_frozen.call1((minimum,))?)?;
    Ok(())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || create_module(py).map(Bound::unbind))?
        .bind(py)
        .clone())
}
