use pyo3::prelude::*;
use pyo3::pyclass::{PyTraverseError, PyVisit};
use pyo3::types::PyModule;

pub const MODULE_PATH: &str = "airflow.listeners.listener";

const CORE_SPECS: [&str; 5] = [
    "airflow._shared.listeners.spec.lifecycle",
    "airflow.listeners.spec.dagrun",
    "airflow._shared.listeners.spec.taskinstance",
    "airflow.listeners.spec.asset",
    "airflow.listeners.spec.importerrors",
];

/// Manage listener registration and expose the Pluggy hook relay.
#[pyclass(module = "airflow.listeners.listener", subclass, dict)]
struct ListenerManager {
    #[pyo3(get, set)]
    pm: Py<PyAny>,
}

#[pymethods]
impl ListenerManager {
    #[new]
    fn new(py: Python<'_>) -> PyResult<Self> {
        let pm = py
            .import("pluggy")?
            .getattr("PluginManager")?
            .call1(("airflow",))?;
        let monitoring = py.import("airflow._shared.listeners.listener")?;
        pm.call_method1(
            "add_hookcall_monitoring",
            (
                monitoring.getattr("_before_hookcall")?,
                monitoring.getattr("_after_hookcall")?,
            ),
        )?;
        Ok(Self { pm: pm.unbind() })
    }

    /// Register the hook specifications declared in a module or class.
    fn add_hookspecs(&self, py: Python<'_>, spec_module: &Bound<'_, PyAny>) -> PyResult<()> {
        self.pm
            .bind(py)
            .call_method1("add_hookspecs", (spec_module,))?;
        Ok(())
    }

    #[getter]
    fn has_listeners(&self, py: Python<'_>) -> PyResult<bool> {
        self.pm.bind(py).call_method0("get_plugins")?.is_truthy()
    }

    #[getter]
    fn hook<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.pm.bind(py).getattr("hook")
    }

    fn add_listener(&self, py: Python<'_>, listener: &Bound<'_, PyAny>) -> PyResult<()> {
        let pm = self.pm.bind(py);
        if !pm.call_method1("is_registered", (listener,))?.is_truthy()? {
            pm.call_method1("register", (listener,))?;
        }
        Ok(())
    }

    fn __traverse__(&self, visit: PyVisit<'_>) -> Result<(), PyTraverseError> {
        visit.call(&self.pm)
    }

    fn __clear__(&mut self, py: Python<'_>) {
        self.pm = py.None();
    }

    /// Remove all registered listeners while keeping hook specifications.
    fn clear(&self, py: Python<'_>) -> PyResult<()> {
        let pm = self.pm.bind(py);
        for plugin in pm.call_method0("get_plugins")?.try_iter()? {
            pm.call_method1("unregister", (plugin?,))?;
        }
        Ok(())
    }
}

/// Get the Airflow core listener manager with the core hooks and installed plugins.
#[pyfunction(pass_module)]
fn get_listener_manager<'py>(module: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let manager = module.getattr("ListenerManager")?.call0()?;
    for spec in CORE_SPECS {
        manager.call_method1("add_hookspecs", (py.import(spec)?,))?;
    }
    py.import("airflow.plugins_manager")?
        .call_method1("integrate_listener_plugins", (&manager,))?;
    Ok(manager)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.add_class::<ListenerManager>()?;
    let factory = wrap_pyfunction!(get_listener_manager, module)?;
    let cached = py
        .import("functools")?
        .getattr("cache")?
        .call1((factory,))?;
    module.add("get_listener_manager", cached)?;
    module.add("__all__", vec!["get_listener_manager", "ListenerManager"])?;
    Ok(())
}
