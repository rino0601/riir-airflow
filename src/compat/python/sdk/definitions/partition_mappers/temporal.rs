use pyo3::prelude::*;
use pyo3::types::{PyDict, PyType};
pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, "airflow.sdk.definitions.partition_mappers.temporal")?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let base = py
        .import("airflow.sdk.definitions.partition_mappers.base")?
        .getattr("PartitionMapper")?;
    let attrs = py.import("attrs")?;
    let define = |name: &str, ns: Bound<'_, PyDict>| -> PyResult<()> {
        ns.set_item("__module__", module.name()?)?;
        let ty = py.get_type::<PyType>().call1((name, (&base,), ns))?;
        module.add(name, attrs.call_method1("define", (ty,))?)
    };
    let ns = PyDict::new(py);
    let method = py.import("functools")?.getattr("partialmethod")?;
    for (name, format) in [
        ("StartOfHourMapper", "%Y-%m-%dT%H"),
        ("StartOfDayMapper", "%Y-%m-%d"),
        ("StartOfWeekMapper", "%Y-%m-%d (W%V)"),
        ("StartOfMonthMapper", "%Y-%m"),
        ("StartOfQuarterMapper", "%Y-Q{quarter}"),
        ("StartOfYearMapper", "%Y"),
    ] {
        let fields = PyDict::new(py);
        let annotations = PyDict::new(py);
        for (field, default) in [
            ("_timezone", "UTC"),
            ("input_format", "%Y-%m-%dT%H:%M:%S"),
            ("output_format", format),
        ] {
            annotations.set_item(field, "str")?;
            let options = PyDict::new(py);
            options.set_item("default", default)?;
            options.set_item("kw_only", field != "_timezone")?;
            fields.set_item(field, attrs.call_method("field", (), Some(&options))?)?;
        }
        fields.set_item("__annotations__", annotations)?;
        fields.set_item("default_output_format", format)?;
        fields.set_item(
            "expected_decoded_type",
            py.import("datetime")?.getattr("datetime")?,
        )?;
        fields.set_item(
            "__attrs_post_init__",
            method.call1((wrap_pyfunction!(normalize, module)?,))?,
        )?;
        define(name, fields)?;
    }
    let annotations = PyDict::new(py);
    for key in ["upstream_mapper", "window", "downstream_mapper"] {
        annotations.set_item(key, "object")?;
        let options = PyDict::new(py);
        options.set_item("kw_only", true)?;
        if key == "downstream_mapper" {
            options.set_item("default", py.None())?;
        }
        ns.set_item(key, attrs.call_method("field", (), Some(&options))?)?;
    }
    ns.set_item("__annotations__", annotations)?;
    ns.set_item(
        "__attrs_post_init__",
        method.call1((wrap_pyfunction!(fanout, module)?,))?,
    )?;
    define("FanOutMapper", ns)
}
#[pyfunction]
fn normalize(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let zone = instance.getattr("_timezone")?;
    if zone.extract::<String>().is_ok() {
        instance.setattr(
            "_timezone",
            instance
                .py()
                .import("pendulum")?
                .call_method1("timezone", (zone,))?,
        )?;
    }
    if !instance.getattr("output_format")?.is_truthy()? {
        instance.setattr("output_format", instance.getattr("default_output_format")?)?;
    }
    Ok(())
}
#[pyfunction]
fn fanout(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    if instance.getattr("downstream_mapper")?.is_none() {
        let mapper = match instance.getattr("window")?.get_type().name()?.to_str()? {
            "DayWindow" => "StartOfHourMapper",
            "WeekWindow" | "MonthWindow" => "StartOfDayMapper",
            "QuarterWindow" | "YearWindow" => "StartOfMonthMapper",
            _ => {
                return Err(pyo3::exceptions::PyValueError::new_err(
                    "Explicit downstream mapper required",
                ));
            }
        };
        instance.setattr(
            "downstream_mapper",
            instance
                .py()
                .import("airflow.sdk.definitions.partition_mappers.temporal")?
                .getattr(mapper)?
                .call0()?,
        )?;
    }
    Ok(())
}
