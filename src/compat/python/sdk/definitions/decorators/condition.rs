use pyo3::{
    exceptions::PyTypeError,
    prelude::*,
    types::{PyList, PyTuple},
};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.decorators.condition";

#[pyclass(module = "airflow.sdk.definitions.decorators.condition")]
struct Condition {
    predicate: Py<PyAny>,
    message: Py<PyAny>,
    run_if: bool,
}

#[pymethods]
impl Condition {
    fn __call__<'py>(
        slf: &Bound<'py, Self>,
        task: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = task.py();
        let base = py.import(crate::compat::python::sdk::bases::decorator::MODULE_PATH)?;
        if !task.is_instance(&base.getattr("_TaskDecorator")?)? {
            let name = if slf.borrow().run_if {
                "run_if"
            } else {
                "skip_if"
            };
            return Err(PyTypeError::new_err(format!(
                "{name} can only be used with task. decorate with @task before @{name}."
            )));
        }
        let kwargs = task.getattr("kwargs")?;
        let previous = kwargs.call_method1("get", ("pre_execute",))?;
        let hook = PreExecute {
            condition: slf.clone().unbind(),
            previous: previous.unbind(),
        };
        kwargs.set_item("pre_execute", hook)?;
        Ok(task)
    }
}

// Airflow serializes functools.partial by inspecting the wrapped function's
// Python source, which native methods cannot provide.
#[pyclass(module = "airflow.sdk.definitions.decorators.condition")]
struct PreExecute {
    condition: Py<Condition>,
    previous: Py<PyAny>,
}

#[pymethods]
impl PreExecute {
    // DAG subsets share the hook and its captured callables, like Python functions.
    fn __deepcopy__(slf: Py<Self>, _memo: &Bound<'_, PyAny>) -> Py<Self> {
        slf
    }

    fn __call__(&self, context: &Bound<'_, PyAny>) -> PyResult<()> {
        let py = context.py();
        let previous = self.previous.bind(py);
        if !previous.is_none() {
            previous.call1((context,))?;
        }
        let condition = self.condition.borrow(py);
        let result = condition.predicate.bind(py).call1((context,))?;
        let mut message = condition.message.bind(py).clone();
        let decision = if result.is_instance_of::<PyTuple>() {
            let (decision, custom): (Bound<'_, PyAny>, Bound<'_, PyAny>) = result.extract()?;
            if custom.is_truthy()? {
                message = custom;
            }
            decision
        } else {
            result
        };
        if decision.is_truthy()? != condition.run_if {
            let exception = py
                .import("airflow.sdk.exceptions")?
                .getattr("AirflowSkipException")?;
            return Err(PyErr::from_value(exception.call1((message,))?));
        }
        Ok(())
    }
}

fn decorate(
    condition: Py<PyAny>,
    skip_message: Option<Bound<'_, PyAny>>,
    run_if: bool,
    py: Python<'_>,
) -> PyResult<Condition> {
    let message = match skip_message {
        Some(message) if message.is_truthy()? => message.unbind(),
        _ => "Task was skipped due to condition."
            .into_pyobject(py)?
            .into_any()
            .unbind(),
    };
    Ok(Condition {
        predicate: condition,
        message,
        run_if,
    })
}

#[pyfunction(signature = (condition, skip_message=None))]
fn run_if(
    py: Python<'_>,
    condition: Py<PyAny>,
    skip_message: Option<Bound<'_, PyAny>>,
) -> PyResult<Condition> {
    decorate(condition, skip_message, true, py)
}

#[pyfunction(signature = (condition, skip_message=None))]
fn skip_if(
    py: Python<'_>,
    condition: Py<PyAny>,
    skip_message: Option<Bound<'_, PyAny>>,
) -> PyResult<Condition> {
    decorate(condition, skip_message, false, py)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
    Ok(m)
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add_function(wrap_pyfunction!(run_if, m)?)?;
    m.add_function(wrap_pyfunction!(skip_if, m)?)?;
    m.add("__all__", PyList::new(py, ["run_if", "skip_if"])?)?;
    Ok(())
}
