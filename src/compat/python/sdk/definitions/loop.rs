use pyo3::prelude::*;
use pyo3::types::{IntoPyDict, PyDict};

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, "airflow.sdk.definitions.loop")?;
    let attrs = py.import("attrs")?;
    let fields = PyDict::new(py);
    fields.set_item("stop", attrs.call_method0("field")?)?;
    fields.set_item(
        "reason",
        attrs.call_method(
            "field",
            (),
            Some(&[("default", py.None())].into_py_dict(py)?),
        )?,
    )?;
    let class = attrs.call_method(
        "make_class",
        ("LoopDecision", fields),
        Some(&[("frozen", true)].into_py_dict(py)?),
    )?;
    class.setattr("__module__", module.name()?)?;
    module.add("LoopDecision", class)?;
    Ok(module)
}
