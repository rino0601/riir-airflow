use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PyString, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.bases.operatorlink";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

/// XCom key used to store the full link, unless overridden by the subclass.
#[pyfunction]
fn xcom_key<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let class_name = instance.getattr("__class__")?.getattr("__name__")?;
    PyString::new(instance.py(), "_link_{}").call_method1("format", (class_name,))
}

#[pyfunction]
fn name(_instance: &Bound<'_, PyAny>) -> PyResult<String> {
    Ok(String::new())
}

#[pyfunction]
#[pyo3(signature = (_instance, _operator, *, ti_key), text_signature = "($self, operator, *, ti_key)")]
fn get_link(
    _instance: &Bound<'_, PyAny>,
    _operator: &Bound<'_, PyAny>,
    ti_key: &Bound<'_, PyAny>,
) -> PyResult<String> {
    let _ = ti_key;
    Ok(String::new())
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    let abc = py.import("abc")?;
    let abc_meta = abc.getattr("ABCMeta")?;
    let abstractmethod = abc.getattr("abstractmethod")?;
    let functools = py.import("functools")?;
    let partial = functools.getattr("partial")?;
    let partialmethod = functools.getattr("partialmethod")?;
    let attrs = py.import("attrs")?;
    let builtins = py.import("builtins")?;
    let property_type = builtins.getattr("property")?;

    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item(
        "__doc__",
        "Define an extra link displayed for an operator in the task UI.",
    )?;

    let annotations = PyDict::new(py);
    annotations.set_item("operators", "ClassVar[list[type[BaseOperator]]]")?;
    namespace.set_item("__annotations__", annotations)?;
    namespace.set_item("operators", PyList::empty(py))?;

    // Wrap Rust callables so abc can mark them before creating the class.
    let name_fn = abstractmethod.call1((partial.call1((wrap_pyfunction!(name, &module)?,))?,))?;
    namespace.set_item("name", property_type.call1((name_fn,))?)?;

    let xcom = wrap_pyfunction!(xcom_key, &module)?;
    namespace.set_item("xcom_key", property_type.call1((xcom,))?)?;

    let get_link_fn = partial.call1((wrap_pyfunction!(get_link, &module)?,))?;
    let get_link_fn = abstractmethod.call1((get_link_fn,))?;
    namespace.set_item("get_link", partialmethod.call1((get_link_fn,))?)?;

    let base_operator_link = abc_meta.call1(("BaseOperatorLink", PyTuple::empty(py), namespace))?;

    let define = attrs.getattr("define")?;
    let base_operator_link = define.call1((base_operator_link,))?;

    module.add("BaseOperatorLink", base_operator_link)?;
    Ok(module)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || create_module(py).map(Bound::unbind))?
        .bind(py)
        .clone())
}
