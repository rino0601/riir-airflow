use super::python::sdk::bases::xcom::{
    comms_attr, expect_result, slice_root, supervisor_comms, value_wrapper,
};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyTuple, PyType};

fn sequence(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("collections.abc")?.getattr("Sequence")
}

pub(super) fn lazy_sequence<'py>(
    arg: &Bound<'py, PyAny>,
    ti: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    static CLASS: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
    let py = arg.py();
    let class = CLASS.get_or_try_init(py, || -> PyResult<_> {
        let ns = PyDict::new(py);
        ns.set_item("__module__", "riir_airflow._lowlevel")?;
        ns.set_item("__slots__", ("arg", "ti", "length"))?;
        let method = py.import("functools")?.getattr("partialmethod")?;
        for (name, func) in [
            ("__getitem__", wrap_pyfunction!(lazy_item, py)?),
            ("__len__", wrap_pyfunction!(lazy_len, py)?),
            ("__repr__", wrap_pyfunction!(lazy_repr, py)?),
            ("__eq__", wrap_pyfunction!(lazy_equal, py)?),
            ("__hash__", wrap_pyfunction!(lazy_hash, py)?),
        ] {
            ns.set_item(name, method.call1((func,))?)?;
        }
        Ok(py
            .get_type::<PyType>()
            .call1(("LazyXComSequence", (sequence(py)?,), ns))?
            .unbind())
    })?;
    let result = class.bind(py).call0()?;
    result.setattr("arg", arg)?;
    result.setattr("ti", ti)?;
    result.setattr("length", py.None())?;
    Ok(result)
}

#[pyfunction]
fn lazy_repr(slf: &Bound<'_, PyAny>) -> PyResult<String> {
    let length = slf.getattr("length")?.extract::<Option<usize>>()?;
    Ok(match length {
        None => "LazyXComSequence(<unevaluated length>)".into(),
        Some(n) => format!(
            "LazyXComSequence([{n} item{}])",
            if n == 1 { "" } else { "s" }
        ),
    })
}

#[pyfunction]
fn lazy_len<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let cached = slf.getattr("length")?;
    if !cached.is_none() {
        return Ok(cached);
    }
    let length = mapped_value(slf, None)?;
    slf.setattr("length", &length)?;
    Ok(length)
}

#[pyfunction]
fn lazy_item<'py>(slf: &Bound<'py, PyAny>, key: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    mapped_value(slf, Some(key))
}

#[pyfunction]
fn lazy_equal(slf: &Bound<'_, PyAny>, other: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = slf.py();
    if !other.is_instance(&sequence(py)?)? {
        return Ok(py.NotImplemented());
    }
    let mut right = other.try_iter()?;
    for left in slf.try_iter()? {
        let left = left?;
        if !matches!(right.next().transpose()?, Some(value) if left.eq(&value)?) {
            return Ok(false.into_pyobject(py)?.to_owned().into_any().unbind());
        }
    }
    Ok(right
        .next()
        .transpose()?
        .is_none()
        .into_pyobject(py)?
        .to_owned()
        .into_any()
        .unbind())
}

#[pyfunction]
fn lazy_hash(slf: &Bound<'_, PyAny>) -> PyResult<isize> {
    slf.py().get_type::<PyTuple>().call1((slf,))?.hash()
}

fn mapped_value<'py>(
    sequence: &Bound<'py, PyAny>,
    index: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = sequence.py();
    let arg = sequence.getattr("arg")?;
    let task = arg.getattr("operator")?;
    let fields = PyDict::new(py);
    fields.set_item("key", arg.getattr("key")?)?;
    fields.set_item("dag_id", task.getattr("dag_id")?)?;
    fields.set_item("task_id", task.getattr("task_id")?)?;
    fields.set_item("run_id", sequence.getattr("ti")?.getattr("run_id")?)?;
    let request = match index {
        None => "GetXComCount",
        Some(slice) if slice.is_instance_of::<pyo3::types::PySlice>() => {
            let operator = py.import("operator")?;
            for name in ["step", "start", "stop"] {
                let mut value = slice.getattr(name)?;
                if !value.is_none() {
                    value = operator.call_method1("index", (value,))?;
                    if name == "step" && value.eq(0)? {
                        return Err(PyValueError::new_err("slice step cannot be zero"));
                    }
                }
                fields.set_item(name, value)?;
            }
            "GetXComSequenceSlice"
        }
        Some(key) => {
            fields.set_item(
                "offset",
                py.import("operator")?.call_method1("index", (key,))?,
            )?;
            "GetXComSequenceItem"
        }
    };
    let message = comms_attr(py, request)?.call((), Some(&fields))?;
    let reply = supervisor_comms(py)?.call_method1("send", (message,))?;
    if index.is_none() {
        if reply.is_instance(&comms_attr(py, "ErrorResponse")?)? {
            return Err(pyo3::exceptions::PyRuntimeError::new_err(reply.unbind()));
        }
        expect_result(&reply, "XComCountResponse")?;
        return reply.getattr("len");
    }
    let backend = py
        .import(super::python::sdk::execution_time::xcom::MODULE_PATH)?
        .getattr("XCom")?;
    if let Some(key) = index
        && !key.is_instance_of::<pyo3::types::PySlice>()
    {
        if reply.is_instance(&comms_attr(py, "ErrorResponse")?)? {
            return Err(pyo3::exceptions::PyIndexError::new_err(
                key.clone().unbind(),
            ));
        }
        expect_result(&reply, "XComSequenceIndexResult")?;
        return backend.call_method1("_load", (value_wrapper(py, &reply.getattr("root")?)?,));
    }
    backend.call_method1("_load_many", (slice_root(&reply)?,))
}
