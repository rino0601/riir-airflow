use pyo3::prelude::*;
use pyo3::types::PyDict;

type Obj<'p> = Bound<'p, PyAny>;

pub(super) fn register_default(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(__getattr__, m)?)
}

#[pyfunction(pass_module)]
fn __getattr__<'py>(m: &Bound<'py, PyModule>, name: &str) -> PyResult<Obj<'py>> {
    if name != "_default_timezone" {
        return Err(pyo3::exceptions::PyAttributeError::new_err(name.to_owned()));
    }
    let zone = default_zone(m.py())?;
    m.setattr(name, &zone)?;
    Ok(zone)
}

fn default_zone(py: Python<'_>) -> PyResult<Obj<'_>> {
    let pendulum = py.import("pendulum")?;
    py.import("airflow.sdk.configuration")?
        .getattr("conf")?
        .call_method1("get_mandatory_value", ("core", "default_timezone"))
        .and_then(|name| {
            if name.eq("system")? {
                pendulum.call_method0("local_timezone")
            } else {
                pendulum.call_method1("timezone", (name,))
            }
        })
        .or_else(|_| pendulum.getattr("UTC"))
}

pub(super) fn utc_date<'p>(date: Obj<'p>, default: &Obj<'p>) -> PyResult<Obj<'p>> {
    if date.is_none() {
        return Ok(date);
    }
    let pendulum = date.py().import("pendulum")?;
    let aware = if date.getattr("tzinfo")?.is_none() {
        pendulum.call_method1("instance", (date, default))?
    } else {
        date
    };
    let utc = aware.call_method1("astimezone", (pendulum.getattr("UTC")?,))?;
    pendulum.call_method1("instance", (utc,))
}

pub(super) fn utc_now(py: Python<'_>) -> PyResult<Obj<'_>> {
    let dt = py.import("datetime")?;
    dt.getattr("datetime")?
        .call_method1("now", (dt.getattr("UTC")?,))
}

#[pyfunction]
pub(crate) fn _coerce_datetime<'p>(date: Obj<'p>) -> PyResult<Obj<'p>> {
    if date.is_none() {
        return Ok(date);
    }
    let py = date.py();
    let aware = if date.getattr("tzinfo")?.is_none() {
        let kwargs = PyDict::new(py);
        kwargs.set_item("fold", 1)?;
        default_zone(py)?.call_method1(
            "convert",
            (date.call_method("replace", (), Some(&kwargs))?,),
        )?
    } else {
        date
    };
    py.import("pendulum")?.call_method1("instance", (aware,))
}

pub(crate) fn datetime<'py>(py: Python<'py>, date: Option<&str>) -> PyResult<Obj<'py>> {
    let Some(date) = date.filter(|date| !date.is_empty()) else {
        return Ok(py.None().into_bound(py));
    };
    let module = py.import("datetime")?;
    let value = module
        .getattr("datetime")?
        .call_method1("fromisoformat", (date,))?;
    if !value.getattr("tzinfo")?.is_none() {
        return Ok(value);
    }
    let args = PyDict::new(py);
    args.set_item("tzinfo", module.getattr("timezone")?.getattr("utc")?)?;
    value.call_method("replace", (), Some(&args))
}
