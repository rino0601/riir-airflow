use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyInt, PyString, PyTuple, PyType};

use crate::compat::python::sdk::definitions::partition_mappers::wait_policy;

pub const MODULE_PATH: &str = "airflow.sdk.definitions.partition_mappers.base";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn validate_max_downstream_keys(
    _instance: &Bound<'_, PyAny>,
    _attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    if value.is_none()
        || (value.is_instance(value.py().get_type::<PyInt>().as_any())? && !value.lt(1)?)
    {
        return Ok(());
    }
    let message = PyString::new(
        value.py(),
        "max_downstream_keys must be a positive integer or None, got {!r}",
    )
    .call_method1("format", (value,))?;
    Err(PyValueError::new_err(message.unbind()))
}

#[pyfunction]
fn validate_rollup(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let mapper = instance.getattr("upstream_mapper")?;
    let window = instance.getattr("window")?;
    let mapper_type = mapper.getattr("expected_decoded_type")?;
    let window_type = window.getattr("expected_decoded_type")?;
    if mapper_type.is(&window_type) {
        return Ok(());
    }
    let message = PyString::new(
        instance.py(),
        "{} expects decoded values of type {!r}, but {} decodes to {!r}. Pair a window and an upstream mapper whose 'expected_decoded_type' match.",
    )
    .call_method1(
        "format",
        (
            window.get_type().getattr("__name__")?,
            window_type.getattr("__name__")?,
            mapper.get_type().getattr("__name__")?,
            mapper_type.getattr("__name__")?,
        ),
    )?;
    Err(PyTypeError::new_err(message.unbind()))
}

fn annotations<'py>(py: Python<'py>, items: &[(&str, &str)]) -> PyResult<Bound<'py, PyDict>> {
    let values = PyDict::new(py);
    for (name, annotation) in items {
        values.set_item(name, annotation)?;
    }
    Ok(values)
}

fn define_attrs<'py>(py: Python<'py>, class: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    py.import("attrs")?.getattr("define")?.call1((class,))
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let policies = wait_policy::module(py)?;
    let wait_policy_type = policies.getattr("WaitPolicy")?;
    let wait_all = policies.getattr("WaitForAll")?;
    module.add("WaitForAll", &wait_all)?;
    module.add("WaitPolicy", &wait_policy_type)?;

    let py_type = py.get_type::<PyType>();
    let field = py.import("attrs")?.getattr("field")?;

    // Builds the attrs data model that SDK and plugin subclasses extend.
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item(
        "__doc__",
        "Base class for mapping asset event keys to Dag run partitions.",
    )?;
    namespace.set_item(
        "__annotations__",
        annotations(
            py,
            &[
                ("is_rollup", "ClassVar[bool]"),
                ("expected_decoded_type", "ClassVar[type]"),
                ("max_downstream_keys", "int | None"),
            ],
        )?,
    )?;
    namespace.set_item("is_rollup", false)?;
    namespace.set_item("expected_decoded_type", py.get_type::<PyString>())?;
    let options = PyDict::new(py);
    options.set_item("default", py.None())?;
    options.set_item("kw_only", true)?;
    options.set_item(
        "validator",
        wrap_pyfunction!(validate_max_downstream_keys, module)?,
    )?;
    namespace.set_item("max_downstream_keys", field.call((), Some(&options))?)?;
    let partition_mapper = py_type.call1(("PartitionMapper", PyTuple::empty(py), namespace))?;
    let partition_mapper = define_attrs(py, partition_mapper)?;
    module.add("PartitionMapper", &partition_mapper)?;

    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item(
        "__doc__",
        "Rolls up many upstream keys into one downstream partition.\n\n\
         The upstream mapper normalizes the keys, the window declares the expected\n\
         keys, and the wait policy controls when the Dag run fires. The default\n\
         WaitForAll policy requires every expected key.",
    )?;
    namespace.set_item(
        "__annotations__",
        annotations(
            py,
            &[
                ("is_rollup", "ClassVar[bool]"),
                ("upstream_mapper", "PartitionMapper"),
                ("window", "Window"),
                ("wait_policy", "WaitPolicy"),
            ],
        )?,
    )?;
    namespace.set_item("is_rollup", true)?;
    let options = PyDict::new(py);
    options.set_item("kw_only", true)?;
    namespace.set_item("upstream_mapper", field.call((), Some(&options))?)?;
    let options = PyDict::new(py);
    options.set_item("kw_only", true)?;
    namespace.set_item("window", field.call((), Some(&options))?)?;
    let options = PyDict::new(py);
    options.set_item("factory", &wait_all)?;
    options.set_item("kw_only", true)?;
    namespace.set_item("wait_policy", field.call((), Some(&options))?)?;
    namespace.set_item(
        "__attrs_post_init__",
        py.import("functools")?
            .getattr("partialmethod")?
            .call1((wrap_pyfunction!(validate_rollup, module)?,))?,
    )?;
    let bases = PyTuple::new(py, [&partition_mapper])?;
    let rollup_mapper = py_type.call1(("RollupMapper", bases, namespace))?;
    let rollup_mapper = define_attrs(py, rollup_mapper)?;
    module.add("RollupMapper", &rollup_mapper)?;

    Ok(())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || create_module(py).map(Bound::unbind))?
        .bind(py)
        .clone())
}
