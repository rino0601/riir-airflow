use pyo3::exceptions::PyNotImplementedError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyString};

pub const MODULE_PATH: &str = "airflow.sdk.bases.branch";

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let base = py
        .import(crate::compat::python::sdk::bases::operator::MODULE_PATH)?
        .getattr("BaseOperator")?;
    let skip = py
        .import(crate::compat::python::sdk::bases::skipmixin::MODULE_PATH)?
        .getattr("SkipMixin")?;
    let method = py.import("functools")?.getattr("partialmethod")?;
    let mixin = PyDict::new(py);
    mixin.set_item("__module__", MODULE_PATH)?;
    mixin.set_item(
        "do_branch",
        method.call1((wrap_pyfunction!(do_branch, module)?,))?,
    )?;
    let branch = skip.get_type().call1(("BranchMixIn", (skip,), mixin))?;
    module.add("BranchMixIn", &branch)?;

    let operator = PyDict::new(py);
    operator.set_item("__module__", MODULE_PATH)?;
    operator.set_item("inherits_from_skipmixin", true)?;
    operator.set_item(
        "choose_branch",
        method.call1((wrap_pyfunction!(choose_branch, module)?,))?,
    )?;
    operator.set_item("execute", wrap_pyfunction!(execute, module)?)?;
    module.add(
        "BaseBranchOperator",
        base.get_type()
            .call1(("BaseBranchOperator", (base, branch), operator))?,
    )
}

#[pyfunction]
fn choose_branch(_task: &Bound<'_, PyAny>, context: &Bound<'_, PyAny>) -> PyResult<()> {
    let _ = context;
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction]
fn execute<'py>(
    task: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let choice = task.call_method1("choose_branch", (context,))?;
    task.call_method1("do_branch", (context, choice))
}

#[pyfunction]
fn do_branch<'py>(
    task: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
    branches_to_execute: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = task.py();
    let log = task.getattr("log")?;
    log.call_method1("info", ("Branch into %s", &branches_to_execute))?;
    let ti = context.get_item("ti")?;
    if branches_to_execute.is_none() {
        task.call_method1("skip_all_except", (ti, py.None()))?;
        return Ok(branches_to_execute);
    }

    let groups = ti
        .getattr("task")?
        .getattr("dag")?
        .getattr("task_group_dict")?;
    let branches = if branches_to_execute.is_instance_of::<PyString>()
        || !branches_to_execute.is_instance(&py.import("collections.abc")?.getattr("Iterable")?)?
    {
        PyList::new(py, [&branches_to_execute])?.into_any()
    } else {
        branches_to_execute.clone()
    };
    let ids = PyList::empty(py);
    for branch in branches.try_iter()? {
        let branch = branch?;
        let group = groups.call_method1("get", (&branch,))?;
        if group.is_none() {
            ids.append(branch)?;
            continue;
        }
        let roots = PyList::empty(py);
        for root in group.getattr("roots")?.try_iter()? {
            roots.append(root?.getattr("task_id")?)?;
        }
        log.call_method1(
            "info",
            (
                "Expanding task group %s into %s",
                group.getattr("group_id")?,
                &roots,
            ),
        )?;
        ids.call_method1("extend", (roots,))?;
    }
    task.call_method1("skip_all_except", (ti, ids))?;
    Ok(branches_to_execute)
}
