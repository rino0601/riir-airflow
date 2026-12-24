pub mod condition;
pub mod setup_teardown;
pub mod task_group;
use pyo3::{
    exceptions::{PyAttributeError, PyTypeError},
    prelude::*,
    types::{PyDict, PyList, PyTuple},
};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.decorators";

#[pyclass(dict, subclass, module = "airflow.sdk.definitions.decorators")]
struct TaskDecoratorCollection;

#[pymethods]
impl TaskDecoratorCollection {
    #[new]
    fn new() -> Self {
        Self
    }

    fn __getattr__<'py>(slf: &Bound<'py, Self>, name: &str) -> PyResult<Bound<'py, PyAny>> {
        let py = slf.py();
        if name.starts_with("__") {
            let class = slf.get_type().name()?;
            return Err(PyAttributeError::new_err(format!(
                "{class} has no attribute {}",
                name.into_pyobject(py)?.repr()?
            )));
        }
        let decorators = py
            .import(MODULE_PATH)?
            .getattr("ProvidersManagerTaskRuntime")?
            .call0()?
            .getattr("taskflow_decorators")?;
        if !decorators.contains(name)? {
            return Err(PyAttributeError::new_err(format!(
                "task decorator {} not found",
                name.into_pyobject(py)?.repr()?
            )));
        }
        decorators.get_item(name)
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn __call__<'py>(
        slf: &Bound<'py, Self>,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        Self::__getattr__(slf, "python")?.call(args, kwargs)
    }
}

#[pyfunction]
fn result(t: Bound<'_, PyAny>) -> PyResult<Bound<'_, PyAny>> {
    if !t
        .py()
        .import(crate::compat::python::sdk::bases::decorator::MODULE_PATH)?
        .call_method1("is_decorated_task", (&t,))?
        .is_truthy()?
    {
        return Err(PyTypeError::new_err(
            "@result must be used on top of a @task-decorated function",
        ));
    }
    t.setattr("returns_dag_result", true)?;
    Ok(t)
}

#[pyfunction]
fn initialize(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let base = py.import(crate::compat::python::sdk::bases::decorator::MODULE_PATH)?;
    for name in ["TaskDecorator", "is_decorated_task"] {
        m.add(name, base.getattr(name)?)?;
    }
    m.add(
        "dag",
        py.import("airflow.sdk.definitions.dag")?.getattr("dag")?,
    )?;
    let condition = py.import(condition::MODULE_PATH)?;
    let setup = py.import(setup_teardown::MODULE_PATH)?;
    for (name, alias) in [("setup_task", "setup"), ("teardown_task", "teardown")] {
        let function = setup.getattr(name)?;
        m.add(name, &function)?;
        m.add(alias, function)?;
    }
    m.add(
        "task_group",
        py.import(task_group::MODULE_PATH)?.getattr("task_group")?,
    )?;
    m.add(
        "ProvidersManagerTaskRuntime",
        py.import("airflow.sdk.providers_manager_runtime")?
            .getattr("ProvidersManagerTaskRuntime")?,
    )?;
    let class = py.get_type::<TaskDecoratorCollection>();
    for name in ["run_if", "skip_if"] {
        let function = condition.getattr(name)?;
        m.add(name, &function)?;
        class.setattr(
            name,
            py.import("builtins")?
                .call_method1("staticmethod", (function,))?,
        )?;
    }
    m.add_class::<TaskDecoratorCollection>()?;
    m.add("task", class.call0()?)?;
    m.add_function(wrap_pyfunction!(result, m)?)?;
    m.setattr(
        "__all__",
        PyList::new(
            py,
            [
                "TaskDecorator",
                "TaskDecoratorCollection",
                "dag",
                "result",
                "task",
                "task_group",
                "setup",
                "teardown",
            ],
        )?,
    )
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    m.add("_riir_exec_module", wrap_pyfunction!(initialize, &m)?)?;
    Ok(m)
}

const PACKAGE: &str = "airflow.decorators";
const BASE: &str = "airflow.decorators.base";

// Plugins can import these aliases while Airflow is still initializing the SDK.
#[pyfunction(name = "__getattr__", pass_module)]
fn resolve<'py>(module: &Bound<'py, PyModule>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let path = module.name()?;
    let target = match (path.to_str()?, name) {
        (PACKAGE, "dag" | "setup" | "task" | "task_group" | "teardown") => "airflow.sdk",
        (BASE, "TaskDecoratorCollection") => MODULE_PATH,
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

pub fn register_legacy(modules: &Bound<'_, PyDict>) -> PyResult<()> {
    let py = modules.py();
    let package = PyModule::new(py, PACKAGE)?;
    package.setattr("__path__", PyList::empty(py))?;
    package.add_function(wrap_pyfunction!(resolve, &package)?)?;
    modules.set_item(PACKAGE, package)?;
    let base = PyModule::new(py, BASE)?;
    base.add_function(wrap_pyfunction!(resolve, &base)?)?;
    modules.set_item(BASE, base)
}
