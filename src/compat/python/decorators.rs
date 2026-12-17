use pyo3::{
    exceptions::PyAttributeError,
    prelude::*,
    types::{PyDict, PyList},
};

const PACKAGE: &str = "airflow.decorators";
const BASE: &str = "airflow.decorators.base";

// Plugins can import these aliases while Airflow is still initializing the SDK.
#[pyfunction(name = "__getattr__", pass_module)]
fn resolve<'py>(module: &Bound<'py, PyModule>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let path = module.name()?;
    let target = match (path.to_str()?, name) {
        (PACKAGE, "dag" | "setup" | "task" | "task_group" | "teardown") => "airflow.sdk",
        (BASE, "TaskDecoratorCollection") => super::sdk::definitions::decorators::MODULE_PATH,
        (
            BASE,
            "DecoratedMappedOperator"
            | "DecoratedOperator"
            | "TaskDecorator"
            | "get_unique_task_id"
            | "task_decorator_factory",
        ) => crate::compat::python::sdk::bases::decorator::MODULE_PATH,
        _ => {
            return Err(PyAttributeError::new_err(format!(
                "module '{path}' has no attribute '{name}'"
            )));
        }
    };
    module.py().import(target)?.getattr(name)
}

pub fn register(modules: &Bound<'_, PyDict>) -> PyResult<()> {
    let py = modules.py();
    let package = PyModule::new(py, PACKAGE)?;
    package.setattr("__path__", PyList::empty(py))?;
    package.add_function(wrap_pyfunction!(resolve, &package)?)?;
    modules.set_item(PACKAGE, package)?;
    let base = PyModule::new(py, BASE)?;
    base.add_function(wrap_pyfunction!(resolve, &base)?)?;
    modules.set_item(BASE, base)
}
