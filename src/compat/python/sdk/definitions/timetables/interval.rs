use std::sync::OnceLock;

use pyo3::prelude::*;
use pyo3::types::{PyModule, PyType};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.timetables.interval";

static MODULE: OnceLock<Py<PyModule>> = OnceLock::new();

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    if let Some(module) = MODULE.get() {
        return Ok(module.bind(py).clone());
    }
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(MODULE.get_or_init(|| module.unbind()).bind(py).clone())
}

// The public union also defines which schedule objects a DAG accepts.
// Pass matching objects through intact so calendar offsets retain their rules.
pub(crate) fn delta_type(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let timedelta = py.import("datetime")?.getattr("timedelta")?;
    let relativedelta = py
        .import("dateutil.relativedelta")?
        .getattr("relativedelta")?;
    timedelta.call_method1("__or__", (relativedelta,))
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let base = py
        .import(crate::compat::python::sdk::bases::timetable::MODULE_PATH)?
        .getattr("BaseTimetable")?;
    module.add("Delta", delta_type(py)?)?;

    let define = py.import("attrs")?.getattr("define")?;
    for (name, cron) in [
        ("CronDataIntervalTimetable", true),
        ("DeltaDataIntervalTimetable", false),
    ] {
        let ns = crate::compat::timetable::schedule_fields(module, cron)?;
        let class = py.get_type::<PyType>().call1((name, (&base,), ns))?;
        module.add(name, define.call1((class,))?)?;
    }
    Ok(())
}
