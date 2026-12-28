use pyo3::prelude::*;

type Obj<'p> = Bound<'p, PyAny>;

pub(super) fn register_default(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let pendulum = py.import("pendulum")?;
    let zone = py
        .import("airflow.sdk.configuration")?
        .getattr("conf")?
        .call_method1("get_mandatory_value", ("core", "default_timezone"))
        .and_then(|name| {
            if name.eq("system")? {
                pendulum.call_method0("local_timezone")
            } else {
                pendulum.call_method1("timezone", (name,))
            }
        })
        .or_else(|_| pendulum.getattr("UTC"))?;
    m.add("_default_timezone", zone)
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
