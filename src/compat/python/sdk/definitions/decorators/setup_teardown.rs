use crate::compat::setup_teardown::SetupTeardownContext;
use pyo3::{
    prelude::*,
    types::{PyDict, PyFunction, PyList},
};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.decorators.setup_teardown";
type Obj<'py> = Bound<'py, PyAny>;

pub(crate) fn error(py: Python<'_>, message: &str) -> PyResult<PyErr> {
    Ok(PyErr::from_value(
        py.import("airflow.sdk.exceptions")?
            .getattr("AirflowException")?
            .call1((message,))?,
    ))
}

fn task(func: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = func.py();
    if func.is_instance_of::<PyFunction>() {
        let decorator =
            crate::compat::provider_runtime::decorator(py, "python")?.ok_or_else(|| {
                pyo3::exceptions::PyModuleNotFoundError::new_err(
                    "No provider registered the Python task decorator",
                )
            })?;
        return decorator.call1((func,));
    }
    if func.is_instance(
        &py.import(super::task_group::MODULE_PATH)?
            .getattr("_TaskGroupFactory")?,
    )? {
        return Err(error(
            py,
            "Task groups cannot be marked as setup or teardown.",
        )?);
    }
    Ok(func)
}

#[pyfunction]
fn setup_task(func: Obj<'_>) -> PyResult<Obj<'_>> {
    let task = task(func)?;
    task.setattr("is_setup", true)?;
    Ok(task)
}

#[pyfunction]
fn teardown(on_failure_fail_dagrun: bool, func: Obj<'_>) -> PyResult<Obj<'_>> {
    let task = task(func)?;
    task.setattr("is_teardown", true)?;
    task.setattr("on_failure_fail_dagrun", on_failure_fail_dagrun)?;
    Ok(task)
}

#[pyfunction(signature=(_func=None, *, on_failure_fail_dagrun=false))]
fn teardown_task<'py>(
    py: Python<'py>,
    _func: Option<Obj<'py>>,
    on_failure_fail_dagrun: bool,
) -> PyResult<Obj<'py>> {
    if let Some(func) = _func {
        return teardown(on_failure_fail_dagrun, func);
    }
    py.import("functools")?.call_method1(
        "partial",
        (wrap_pyfunction!(teardown, py)?, on_failure_fail_dagrun),
    )
}

#[pyfunction]
fn init(slf: Obj<'_>, tasks: Obj<'_>) -> PyResult<()> {
    slf.setattr("tasks", &tasks)?;
    slf.py()
        .get_type::<PyList>()
        .call_method1("__init__", (&slf, tasks))?;
    Ok(())
}

#[pyfunction]
fn enter(slf: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = slf.py();
    let base = py
        .import(crate::compat::python::sdk::bases::operator::MODULE_PATH)?
        .getattr("BaseOperator")?;
    let operators = PyList::empty(py);
    let references = PyList::empty(py);
    for item in slf.getattr("tasks")?.try_iter()? {
        let item = item?;
        let op = if item.is_instance(&base)? {
            operators.append(&item)?;
            item
        } else {
            let op = item.getattr("operator")?;
            references.append(&op)?;
            op
        };
        if !op.getattr("is_setup")?.is_truthy()? && !op.getattr("is_teardown")?.is_truthy()? {
            return Err(error(
                py,
                "Only setup/teardown tasks can be used as context managers.",
            )?);
        }
    }
    // Airflow uses XComArg operators only when no operators were supplied directly.
    let tasks = if operators.is_empty() {
        references
    } else {
        operators
    };
    SetupTeardownContext::enter(tasks.into_any())
}

#[pyfunction]
fn exit(slf: Obj<'_>, exc_type: Obj<'_>, exc_val: Obj<'_>, exc_tb: Obj<'_>) -> PyResult<()> {
    let _ = (exc_type, exc_val, exc_tb);
    SetupTeardownContext::exit(slf.py())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
    Ok(m)
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add_function(wrap_pyfunction!(setup_task, m)?)?;
    m.add_function(wrap_pyfunction!(teardown_task, m)?)?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    let method = py.import("functools")?.getattr("partialmethod")?;
    for (name, function) in [
        ("__init__", wrap_pyfunction!(init, m)?),
        ("__enter__", wrap_pyfunction!(enter, m)?),
        ("__exit__", wrap_pyfunction!(exit, m)?),
    ] {
        ns.set_item(name, method.call1((function,))?)?;
    }
    let wrapper = py
        .import("builtins")?
        .call_method1("type", ("ContextWrapper", (py.get_type::<PyList>(),), ns))?;
    m.add("ContextWrapper", &wrapper)?;
    m.add("context_wrapper", wrapper)?;
    Ok(())
}
