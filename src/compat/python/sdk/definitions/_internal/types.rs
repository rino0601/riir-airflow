use pyo3::prelude::*;

#[pyclass(subclass, module = "airflow.sdk.definitions._internal.types")]
struct ArgNotSet;

#[pymethods]
impl ArgNotSet {
    #[new]
    fn new() -> Self {
        Self
    }

    fn __copy__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    fn __deepcopy__(slf: Py<Self>, _memo: &Bound<'_, PyAny>) -> Py<Self> {
        slf
    }
}

#[pyclass(extends=ArgNotSet, module="airflow.sdk.definitions._internal.types")]
struct SetDuringExecution;

#[pymethods]
impl SetDuringExecution {
    #[new]
    fn new() -> PyClassInitializer<Self> {
        PyClassInitializer::from(ArgNotSet).add_subclass(Self)
    }
    #[staticmethod]
    fn serialize() -> &'static str {
        "DYNAMIC (set during execution)"
    }
}

#[pyfunction]
fn is_arg_set(value: &Bound<'_, PyAny>) -> bool {
    !value.is_instance_of::<ArgNotSet>()
}

pub(crate) fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, "airflow.sdk.definitions._internal.types")?;
    m.add_class::<ArgNotSet>()?;
    m.add_class::<SetDuringExecution>()?;
    m.add("NOTSET", Py::new(py, ArgNotSet)?)?;
    m.add(
        "SET_DURING_EXECUTION",
        Py::new(py, SetDuringExecution::new())?,
    )?;
    m.add_function(wrap_pyfunction!(is_arg_set, &m)?)?;
    Ok(m)
}
