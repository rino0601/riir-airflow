//! Shared Python object references for DAG authoring and import callbacks.
use pyo3::prelude::*;
use pyo3::types::PySet;
use std::cell::RefCell;

type Obj<'py> = Bound<'py, PyAny>;
type Stack = RefCell<Vec<Py<PyAny>>>;

thread_local! {
    static DAGS: Stack = const { RefCell::new(Vec::new()) };
    static GROUPS: Stack = const { RefCell::new(Vec::new()) };
    static IMPORTS: RefCell<Vec<(Py<PyAny>, Py<PySet>)>> = const { RefCell::new(Vec::new()) };
}

pub fn push_dag(dag: &Obj<'_>) {
    DAGS.with_borrow_mut(|stack| stack.push(dag.clone().unbind()));
}

pub fn current_dag(py: Python<'_>) -> Obj<'_> {
    DAGS.with_borrow(|stack| {
        stack
            .last()
            .map_or_else(|| py.None().into_bound(py), |dag| dag.bind(py).clone())
    })
}

pub fn pop_dag(py: Python<'_>) -> PyResult<()> {
    let Some(dag) = DAGS.with_borrow_mut(Vec::pop) else {
        return Err(pyo3::exceptions::PyIndexError::new_err("empty DAG stack"));
    };
    let registration = IMPORTS.with_borrow(|stack| {
        stack
            .last()
            .map(|(name, set)| (name.bind(py).clone(), set.bind(py).clone()))
    });
    if let Some((name, set)) = registration {
        let dag = dag.bind(py);
        if !dag.is_none() && dag.getattr("auto_register")?.is_truthy()? {
            let module = py.import("sys")?.getattr("modules")?.get_item(name)?;
            set.add((dag, module))?;
        }
    }
    Ok(())
}

pub fn push_group(group: &Obj<'_>) {
    GROUPS.with_borrow_mut(|stack| stack.push(group.clone().unbind()));
}

pub fn pop_group() -> PyResult<()> {
    GROUPS
        .with_borrow_mut(Vec::pop)
        .ok_or_else(|| pyo3::exceptions::PyIndexError::new_err("empty TaskGroup stack"))?;
    Ok(())
}

pub fn group_active() -> bool {
    GROUPS.with_borrow(|stack| !stack.is_empty())
}

pub fn current_group<'py>(py: Python<'py>, dag: Option<&Obj<'py>>) -> PyResult<Obj<'py>> {
    if let Some(group) = GROUPS.with_borrow(|stack| stack.last().map(|g| g.bind(py).clone())) {
        return Ok(group);
    }
    let dag = dag
        .filter(|d| !d.is_none())
        .cloned()
        .unwrap_or_else(|| current_dag(py));
    if dag.is_none() {
        Ok(dag)
    } else {
        dag.getattr("task_group")
    }
}

// Nested imports must restore the enclosing collector even on Python exceptions.
pub fn collecting<T>(
    name: &Obj<'_>,
    registered: &Bound<'_, PySet>,
    load: impl FnOnce() -> PyResult<T>,
) -> PyResult<T> {
    IMPORTS
        .with_borrow_mut(|stack| stack.push((name.clone().unbind(), registered.clone().unbind())));
    let result = load();
    IMPORTS.with_borrow_mut(Vec::pop);
    result
}
