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

// BaseOperatorLink has no instance fields. Providers can supply their own
// fields and serialization methods on subclasses.
#[pyfunction]
fn init(_instance: &Bound<'_, PyAny>) {}

#[pyfunction]
fn link_repr(instance: &Bound<'_, PyAny>) -> PyResult<String> {
    let name: String = instance.get_type().getattr("__qualname__")?.extract()?;
    Ok(format!(
        "{}()",
        name.rsplit("<locals>.").next().unwrap_or(&name)
    ))
}

#[pyfunction]
fn equal(instance: &Bound<'_, PyAny>, other: &Bound<'_, PyAny>) -> Py<PyAny> {
    let py = instance.py();
    if instance.get_type().is(other.get_type()) {
        return pyo3::types::PyBool::new(py, true)
            .to_owned()
            .into_any()
            .unbind();
    }
    py.NotImplemented()
}

#[pyfunction]
fn getstate<'py>(instance: &Bound<'py, PyAny>) -> Bound<'py, PyDict> {
    PyDict::new(instance.py())
}

#[pyfunction]
fn setstate(_instance: &Bound<'_, PyAny>, _state: &Bound<'_, PyAny>) {}

#[pyfunction(signature = (instance, **changes))]
fn replace<'py>(
    instance: &Bound<'py, PyAny>,
    changes: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    instance.get_type().call((), changes)
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let abc = py.import("abc")?;
    let abc_meta = abc.getattr("ABCMeta")?;
    let abstractmethod = abc.getattr("abstractmethod")?;
    let functools = py.import("functools")?;
    let partial = functools.getattr("partial")?;
    let partialmethod = functools.getattr("partialmethod")?;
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
    let name_fn = abstractmethod.call1((partial.call1((wrap_pyfunction!(name, module)?,))?,))?;
    namespace.set_item("name", property_type.call1((name_fn,))?)?;

    let xcom = wrap_pyfunction!(xcom_key, module)?;
    namespace.set_item("xcom_key", property_type.call1((xcom,))?)?;

    let get_link_fn = partial.call1((wrap_pyfunction!(get_link, module)?,))?;
    let get_link_fn = abstractmethod.call1((get_link_fn,))?;
    namespace.set_item("get_link", partialmethod.call1((get_link_fn,))?)?;

    namespace.set_item("__slots__", ("__weakref__",))?;
    namespace.set_item("__match_args__", PyTuple::empty(py))?;
    for (key, function) in [
        ("__init__", wrap_pyfunction!(init, module)?),
        ("__repr__", wrap_pyfunction!(link_repr, module)?),
        ("__eq__", wrap_pyfunction!(equal, module)?),
        ("__getstate__", wrap_pyfunction!(getstate, module)?),
        ("__setstate__", wrap_pyfunction!(setstate, module)?),
        ("__replace__", wrap_pyfunction!(replace, module)?),
    ] {
        namespace.set_item(key, partialmethod.call1((function,))?)?;
    }

    let base_operator_link = abc_meta.call1(("BaseOperatorLink", PyTuple::empty(py), namespace))?;
    module.add("BaseOperatorLink", base_operator_link)?;
    Ok(())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || create_module(py).map(Bound::unbind))?
        .bind(py)
        .clone())
}
