use pyo3::prelude::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

#[pyclass(frozen)]
struct Shutdown(AtomicBool);

#[pymethods]
impl Shutdown {
    fn __call__(&self, _signum: i32, _frame: &Bound<'_, PyAny>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct Inputs<'py> {
    pub database: PathBuf,
    pub phases: Bound<'py, PyAny>,
    pub run_limit: i64,
    pub create_limit: i64,
    pub create_runs: bool,
    pub health_threshold: i64,
    shutdown: Bound<'py, Shutdown>,
}

impl Inputs<'_> {
    pub fn stopping(&self) -> PyResult<bool> {
        self.phases.py().check_signals()?;
        Ok(self.shutdown.get().0.load(Ordering::Relaxed))
    }
}

pub(crate) fn with_inputs(
    py: Python<'_>,
    run: impl FnOnce(Inputs<'_>) -> PyResult<()>,
) -> PyResult<()> {
    let signal = py.import("signal")?;
    let shutdown = Bound::new(py, Shutdown(AtomicBool::new(false)))?;
    let interrupt = signal.getattr("SIGINT")?;
    let terminate = signal.getattr("SIGTERM")?;
    let install = signal.getattr("signal")?;
    let old_int = install.call1((&interrupt, &shutdown))?;
    let result = (|| {
        let old_term = install.call1((&terminate, &shutdown))?;
        let result = (|| {
            py.import("riir_airflow._bootstrap")?
                .call_method0("activate")?;
            let phases = py
                .import("riir_airflow._scheduling_inputs")?
                .call_method0("SchedulingInputs")?;
            run(Inputs {
                database: phases.getattr("database")?.extract()?,
                run_limit: phases.getattr("run_limit")?.extract()?,
                create_limit: phases.getattr("create_limit")?.extract()?,
                create_runs: phases.getattr("create_runs")?.extract()?,
                health_threshold: phases.getattr("health_threshold")?.extract()?,
                phases,
                shutdown,
            })
        })();
        install.call1((terminate, old_term))?;
        result
    })();
    install.call1((interrupt, old_int))?;
    result
}
