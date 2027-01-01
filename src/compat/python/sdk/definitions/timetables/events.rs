use pyo3::prelude::*;
use pyo3::types::{PyDict, PyType};
pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, "airflow.sdk.definitions.timetables.events")?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let base = py
        .import("airflow.sdk.bases.timetable")?
        .getattr("BaseTimetable")?;
    let attrs = py.import("attrs")?;
    let define = |name: &str, ns: Bound<'_, PyDict>| -> PyResult<()> {
        ns.set_item("__module__", module.name()?)?;
        let ty = py.get_type::<PyType>().call1((name, (&base,), ns))?;
        module.add(name, attrs.call_method1("define", (ty,))?)
    };
    let ns = PyDict::new(py);
    let annotations = PyDict::new(py);
    for key in [
        "event_dates",
        "restrict_to_events",
        "presorted",
        "description",
    ] {
        annotations.set_item(key, "object")?;
    }
    ns.set_item("__annotations__", annotations)?;
    let options = PyDict::new(py);
    options.set_item("kw_only", true)?;
    for field in ["restrict_to_events", "presorted", "description"] {
        if field == "description" {
            options.set_item("default", py.None())?;
        } else {
            options.set_item("default", false)?;
        }
        ns.set_item(field, attrs.call_method("field", (), Some(&options))?)?;
    }
    ns.set_item(
        "__attrs_post_init__",
        py.import("functools")?
            .call_method1("partialmethod", (wrap_pyfunction!(normalize, module)?,))?,
    )?;
    define("EventsTimetable", ns)
}
#[pyfunction]
fn normalize(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let name = if instance.getattr("presorted")?.is_truthy()? {
        "sorted"
    } else {
        "list"
    };
    instance.setattr(
        "event_dates",
        instance
            .py()
            .import("builtins")?
            .call_method1(name, (instance.getattr("event_dates")?,))?,
    )
}
