use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PySet, PyString, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.sdk.bases.skipmixin";

const XCOM_SKIPMIXIN_KEY: &str = "skipmixin_key";
const XCOM_SKIPMIXIN_SKIPPED: &str = "skipped";
const XCOM_SKIPMIXIN_FOLLOWED: &str = "followed";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn _ensure_tasks<'py>(nodes: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyList>> {
    // BaseOperator imports SkipMixin while defining its own class.
    let py = nodes.py();
    let operator = py
        .import("airflow.sdk.bases.operator")?
        .getattr("BaseOperator")?;
    let mapped = py
        .import("airflow.sdk.definitions.mappedoperator")?
        .getattr("MappedOperator")?;
    let types = PyTuple::new(py, [operator, mapped])?;
    let tasks = PyList::empty(py);
    for node in nodes.try_iter()? {
        let node = node?;
        if node.is_instance(types.as_any())? {
            tasks.append(node)?;
        }
    }
    Ok(tasks)
}

fn sdk_exception<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import("airflow.sdk.exceptions")?.getattr(name)
}

#[pyfunction]
fn _set_state_to_skipped(tasks: &Bound<'_, PyAny>, map_index: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = tasks.py();
    // NotPreviouslySkippedDep handles future mapped instances from the XCom.
    if tasks.is_truthy()? && map_index.eq(-1)? {
        let kwargs = PyDict::new(py);
        kwargs.set_item("tasks", tasks)?;
        let exception = sdk_exception(py, "DownstreamTasksSkipped")?.call((), Some(&kwargs))?;
        return Err(PyErr::from_value(exception));
    }
    Ok(())
}

fn push_selection(ti: &Bound<'_, PyAny>, kind: &str, ids: &Bound<'_, PyList>) -> PyResult<()> {
    let payload = PyDict::new(ti.py());
    payload.set_item(kind, ids)?;
    let kwargs = PyDict::new(ti.py());
    kwargs.set_item("key", XCOM_SKIPMIXIN_KEY)?;
    kwargs.set_item("value", payload)?;
    ti.call_method("xcom_push", (), Some(&kwargs))?;
    Ok(())
}

/// Skip task instances in the current DAG run and record the decision in XCom.
#[pyfunction]
fn skip(slf: &Bound<'_, PyAny>, ti: &Bound<'_, PyAny>, tasks: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = slf.py();
    let task_id = py
        .import("builtins")?
        .call_method1("getattr", (slf, "task_id", py.None()))?;
    let tasks = _ensure_tasks(tasks)?;
    if tasks.is_empty() {
        return Ok(());
    }
    let ids = PyList::empty(py);
    for task in tasks.iter() {
        ids.append(task.getattr("task_id")?)?;
    }
    if !task_id.is_none() {
        push_selection(ti, XCOM_SKIPMIXIN_SKIPPED, &ids)?;
    }
    slf.call_method1("_set_state_to_skipped", (ids, ti.getattr("map_index")?))?;
    Ok(())
}

fn branch_error(py: Python<'_>, message: String) -> PyResult<PyErr> {
    Ok(PyErr::from_value(
        sdk_exception(py, "AirflowException")?.call1((message,))?,
    ))
}

fn branch_ids<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PySet>> {
    let py = value.py();
    if value.is_instance_of::<PyString>() {
        return PySet::new(py, [value]);
    }
    if value.is_instance(&py.import("collections.abc")?.getattr("Iterable")?)? {
        let ids = py
            .get_type::<PySet>()
            .call1((value,))?
            .cast_into::<PySet>()?;
        let invalid = PySet::empty(py)?;
        for id in ids.iter() {
            if !id.is_instance_of::<PyString>() {
                invalid.add(PyTuple::new(
                    py,
                    [&id, &id.get_type().getattr("__name__")?],
                )?)?;
            }
        }
        if !invalid.is_empty() {
            return Err(branch_error(
                py,
                format!(
                    "Unable to branch to the specified tasks. The branching function returned invalid 'branch_task_ids': {}. Please check that your function returns an Iterable of valid task IDs that exist in your DAG.",
                    invalid.repr()?
                ),
            )?);
        }
        return Ok(ids);
    }
    if value.is_none() {
        return PySet::empty(py);
    }
    Err(branch_error(
        py,
        format!(
            "'branch_task_ids' must be either None, a task ID, or an Iterable of IDs, but got {}.",
            value.get_type().getattr("__name__")?.repr()?
        ),
    )?)
}

/// Skip immediate downstream tasks outside the selected branches.
#[pyfunction]
fn skip_all_except(
    slf: &Bound<'_, PyAny>,
    ti: &Bound<'_, PyAny>,
    branch_task_ids: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let py = slf.py();
    let branches = if branch_task_ids.is_truthy()?
        && branch_task_ids.is_instance(&py.import("types")?.getattr("GeneratorType")?)?
    {
        py.get_type::<PyList>().call1((branch_task_ids,))?
    } else {
        branch_task_ids.clone()
    };
    let log = slf.getattr("log")?;
    let branches = branch_ids(&branches)?;
    log.call_method1("info", ("Following branch %s", &branches))?;

    let task = ti.getattr("task")?;
    let dag = ti.getattr("task")?.getattr("dag")?;
    let valid = py.get_type::<PySet>().call1((dag.getattr("task_ids")?,))?;
    let invalid = branches
        .call_method1("difference", (valid,))?
        .cast_into::<PySet>()?;
    if !invalid.is_empty() {
        return Err(branch_error(
            py,
            format!(
                "'branch_task_ids' must contain only valid task_ids. Invalid tasks found: {}.",
                invalid.repr()?
            ),
        )?);
    }

    let downstream = _ensure_tasks(&task.getattr("downstream_list")?)?;
    if downstream.is_empty() {
        return Ok(());
    }

    // Keep shared joins reachable through any selected branch.
    let roots = PyList::new(py, branches.iter())?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("upstream", false)?;
    for root in roots.iter() {
        let relatives = dag.call_method1("get_task", (root,))?.call_method(
            "get_flat_relative_ids",
            (),
            Some(&kwargs),
        )?;
        branches.call_method1("update", (relatives,))?;
    }

    let skipped = PyList::empty(py);
    for task in downstream.iter() {
        if !branches.contains(task.getattr("task_id")?)? {
            skipped.append(PyTuple::new(
                py,
                [task.getattr("task_id")?, ti.getattr("map_index")?],
            )?)?;
        }
    }
    let followed = PyList::empty(py);
    for task in downstream.iter() {
        if branches.contains(task.getattr("task_id")?)? {
            followed.append(task.getattr("task_id")?)?;
        }
    }
    log.call_method1("info", ("Skipping tasks %s", &skipped))?;
    push_selection(ti, XCOM_SKIPMIXIN_FOLLOWED, &followed)?;
    slf.call_method1("_set_state_to_skipped", (skipped, ti.getattr("map_index")?))?;
    Ok(())
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let logging_mixin = py
        .import("airflow.sdk.definitions._internal.logging_mixin")?
        .getattr("LoggingMixin")?;
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__doc__", "A Mixin to skip Tasks Instances.")?;
    let partialmethod = py.import("functools")?.getattr("partialmethod")?;
    for (name, function) in [
        ("skip", wrap_pyfunction!(skip, module)?),
        (
            "skip_all_except",
            wrap_pyfunction!(skip_all_except, module)?,
        ),
    ] {
        namespace.set_item(name, partialmethod.call1((function,))?)?;
    }
    let staticmethod = py.import("builtins")?.getattr("staticmethod")?;
    namespace.set_item(
        "_set_state_to_skipped",
        staticmethod.call1((wrap_pyfunction!(_set_state_to_skipped, module)?,))?,
    )?;
    let bases = PyTuple::new(py, [logging_mixin])?;
    module.add(
        "SkipMixin",
        py.get_type::<PyType>()
            .call1(("SkipMixin", bases, namespace))?,
    )?;
    module.add_function(wrap_pyfunction!(_ensure_tasks, module)?)?;
    module.add("XCOM_SKIPMIXIN_KEY", XCOM_SKIPMIXIN_KEY)?;
    module.add("XCOM_SKIPMIXIN_SKIPPED", XCOM_SKIPMIXIN_SKIPPED)?;
    module.add("XCOM_SKIPMIXIN_FOLLOWED", XCOM_SKIPMIXIN_FOLLOWED)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || {
            let module = PyModule::new(py, MODULE_PATH)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            Ok::<_, PyErr>(module.unbind())
        })?
        .bind(py)
        .clone())
}
