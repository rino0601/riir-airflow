use std::sync::OnceLock;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyModule, PyType};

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
    let cron_mixin = py
        .import("airflow.sdk.definitions.timetables._cron")?
        .getattr("CronMixin")?;
    let delta_mixin = py
        .import("airflow.sdk.definitions.timetables._delta")?
        .getattr("DeltaMixin")?;
    module.add("Delta", delta_type(py)?)?;

    // The attrs mixins provide the instance layout, constructor and validation.
    // Keep them first in the MRO so their descriptors also work for subclasses.
    let metaclass = py.get_type::<PyType>();
    for (name, mixin, doc) in [
        (
            "CronDataIntervalTimetable",
            cron_mixin,
            "Timetable that schedules data intervals with a cron expression.",
        ),
        (
            "DeltaDataIntervalTimetable",
            delta_mixin,
            "Timetable that schedules data intervals with a time delta.",
        ),
    ] {
        let attrs = PyDict::new(py);
        attrs.set_item("__module__", MODULE_PATH)?;
        attrs.set_item("__doc__", doc)?;
        module.add(name, metaclass.call1((name, (mixin, &base), attrs))?)?;
    }
    Ok(())
}
