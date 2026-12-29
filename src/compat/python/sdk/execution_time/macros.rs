use pyo3::prelude::*;

#[pyfunction]
pub(crate) fn ds_add(py: Python<'_>, ds: &str, days: i64) -> PyResult<String> {
    let dt = py.import("datetime")?;
    let start = dt
        .getattr("datetime")?
        .call_method1("strptime", (ds, "%Y-%m-%d"))?;
    let delta = dt.call_method1("timedelta", (days,))?;
    start
        .add(delta)?
        .call_method1("strftime", ("%Y-%m-%d",))?
        .extract()
}
