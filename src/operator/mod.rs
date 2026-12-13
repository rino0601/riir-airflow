mod defaults;
mod execution;
use execution::*;
mod mapping;
use defaults::{apply_defaults, get_merged_defaults};
use pyo3::{
    exceptions::{PyRuntimeError, PyTypeError, PyValueError},
    prelude::*,
    types::{PyDict, PyTuple},
};
pub const MODULE_PATH: &str = "airflow.sdk.bases.operator";
type Obj<'p> = Bound<'p, PyAny>;
type Dict<'p> = Bound<'p, PyDict>;

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    // dataclasses resolves postponed ClassVar annotations through sys.modules
    // while the loader is still initializing the SDK declaration.
    m.add("ClassVar", py.import("typing")?.getattr("ClassVar")?)?;
    m.add_function(wrap_pyfunction!(_riir_exec_module_with_upstream, &m)?)?;
    m.add_function(wrap_pyfunction!(chain, &m)?)?;
    m.add_function(wrap_pyfunction!(chain_linear, &m)?)?;
    m.add_function(wrap_pyfunction!(cross_downstream, &m)?)?;
    m.add_function(wrap_pyfunction!(get_merged_defaults, &m)?)?;
    m.add_function(wrap_pyfunction!(parse_retries, &m)?)?;
    m.add_function(wrap_pyfunction!(coerce_timedelta, &m)?)?;
    m.add_function(wrap_pyfunction!(coerce_resources, &m)?)?;
    Ok(m)
}

#[pyfunction]
fn _riir_exec_module_with_upstream(
    m: &Bound<'_, PyModule>,
    upstream: &Bound<'_, PyModule>,
) -> PyResult<()> {
    let py = m.py();
    // Retain the SDK dataclass schema and the task runner's shared sentinel.
    for key in [
        "__all__",
        "ExecutorSafeguard",
        "OPERATOR_DEFAULTS",
        "BASEOPERATOR_ARGS_EXPECTED_TYPES",
        "TRIGGER_FAIL_REPR",
        "TriggerFailureReason",
        "event_loop",
    ] {
        m.add(key, upstream.getattr(key)?)?;
    }
    let builtins = py.import("builtins")?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item(
        "_apply_defaults",
        builtins
            .getattr("staticmethod")?
            .call1((wrap_pyfunction!(apply_defaults, m)?,))?,
    )?;
    let meta = builtins.getattr("type")?.call1((
        "BaseOperatorMeta",
        (upstream.getattr("BaseOperatorMeta")?,),
        ns,
    ))?;
    m.add("BaseOperatorMeta", &meta)?;
    let base = upstream.getattr("BaseOperator")?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    // The metaclass wraps the unbound SDK field initializer exactly once.
    ns.set_item(
        "__init__",
        base.getattr("__init__")?.getattr("__wrapped__")?,
    )?;
    ns.set_item("partial", Py::new(py, mapping::Partial)?)?;
    let method = py.import("functools")?.getattr("partialmethod")?;
    ns.set_item(
        "_convert__dag",
        method.call1((wrap_pyfunction!(register, m)?,))?,
    )?;
    ns.set_item(
        "_set_xcomargs_dependencies",
        method.call1((wrap_pyfunction!(dependencies, m)?,))?,
    )?;
    ns.set_item(
        "_set_xcomargs_dependency",
        method.call1((wrap_pyfunction!(dependency, m)?,))?,
    )?;
    ns.set_item(
        "prepare_for_execution",
        method.call1((wrap_pyfunction!(prepare_for_execution, m)?,))?,
    )?;
    ns.set_item("defer", method.call1((wrap_pyfunction!(defer, m)?,))?)?;
    ns.set_item(
        "resume_execution",
        method.call1((wrap_pyfunction!(resume_execution, m)?,))?,
    )?;
    ns.set_item(
        "render_template_fields",
        method.call1((wrap_pyfunction!(render_template_fields, m)?,))?,
    )?;
    let operator = meta.call1(("BaseOperator", (base,), ns))?;
    m.add("BaseOperator", &operator)?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    let asynchronous = upstream.getattr("BaseAsyncOperator")?;
    for key in ["aexecute", "is_async"] {
        ns.set_item(key, asynchronous.getattr(key)?)?;
    }
    ns.set_item("execute", wrap_pyfunction!(execute, m)?)?;
    m.add(
        "BaseAsyncOperator",
        meta.call1(("BaseAsyncOperator", (operator,), ns))?,
    )?;
    Ok(())
}

#[pyfunction]
fn register<'p>(task: Obj<'p>, dag: Obj<'p>) -> PyResult<Obj<'p>> {
    if dag.is_none() {
        return Ok(dag);
    }
    if !dag.is_instance(
        &task
            .py()
            .import("airflow.sdk.definitions.dag")?
            .getattr("DAG")?,
    )? {
        return Err(PyTypeError::new_err(format!(
            "Expected dag; received {}",
            dag.get_type().name()?
        )));
    }
    let current = task.getattr("_dag")?;
    if !current.is_none() && !current.is(&dag) {
        return Err(PyValueError::new_err(format!(
            "The dag assigned to {task} can not be changed."
        )));
    }
    if !task.getattr("_BaseOperator__from_mapped")?.is_truthy()?
        && !dag
            .getattr("task_dict")?
            .call_method1("get", (task.getattr("task_id")?,))?
            .is(&task)
    {
        dag.call_method1("add_task", (&task,))?;
    }
    Ok(dag)
}

#[pyfunction]
fn dependencies(task: Obj<'_>) -> PyResult<()> {
    let unset = task
        .py()
        .import("airflow.sdk.definitions._internal.types")?
        .getattr("NOTSET")?;
    for field in task.getattr("template_fields")?.try_iter()? {
        let field = field?;
        let value = task
            .py()
            .import("builtins")?
            .call_method1("getattr", (&task, &field, &unset))?;
        if !value.is(&unset) {
            dependency(task.clone(), field, value)?;
        }
    }
    Ok(())
}
#[pyfunction]
fn dependency(task: Obj<'_>, field: Obj<'_>, newvalue: Obj<'_>) -> PyResult<()> {
    if task.getattr("template_fields")?.contains(field)? {
        task.py()
            .import("airflow.sdk.definitions.xcom_arg")?
            .getattr("XComArg")?
            .call_method1("apply_upstream_relationship", (task, newvalue))?;
    }
    Ok(())
}
#[pyfunction]
fn parse_retries(retries: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = retries.py();
    if retries.is_none() {
        return py.import("builtins")?.getattr("int")?.call0();
    }
    py.import("builtins")?
        .getattr("int")?
        .call1((&retries,))
        .or_else(|e| {
            if e.is_instance_of::<PyTypeError>(py) || e.is_instance_of::<PyValueError>(py) {
                Err(PyRuntimeError::new_err(format!(
                    "'retries' type must be int, not {}",
                    retries.get_type().name()?
                )))
            } else {
                Err(e)
            }
        })
}
#[pyfunction(signature=(value,*,key=None))]
fn coerce_timedelta<'p>(value: Obj<'p>, key: Option<Obj<'p>>) -> PyResult<Obj<'p>> {
    let _ = key;
    let delta = value.py().import("datetime")?.getattr("timedelta")?;
    if value.is_instance(&delta)? {
        Ok(value)
    } else {
        delta.call1((0, value))
    }
}
#[pyfunction]
fn coerce_resources(resources: Obj<'_>) -> PyResult<Obj<'_>> {
    if resources.is_none() {
        return Ok(resources);
    }
    resources
        .py()
        .import("airflow.sdk.definitions.operator_resources")?
        .getattr("Resources")?
        .call((), Some(resources.cast()?))
}

fn mixin(py: Python<'_>) -> PyResult<Obj<'_>> {
    py.import("airflow.sdk.definitions._internal.abstractoperator")?
        .getattr("DependencyMixin")
}
#[pyfunction(signature=(*tasks))]
fn chain(tasks: &Bound<'_, PyTuple>) -> PyResult<()> {
    let dependency = mixin(tasks.py())?;
    let sequence = tasks.py().import("collections.abc")?.getattr("Sequence")?;
    for i in 1..tasks.len() {
        let a = tasks.get_item(i - 1)?;
        let b = tasks.get_item(i)?;
        if a.is_instance(&dependency)? {
            a.call_method1("set_downstream", (b,))?;
        } else if b.is_instance(&dependency)? {
            b.call_method1("set_upstream", (a,))?;
        } else if !a.is_instance(&sequence)? || !b.is_instance(&sequence)? {
            return Err(PyTypeError::new_err(format!(
                "Chain not supported between instances of {} and {}",
                a.get_type(),
                b.get_type()
            )));
        } else if a.len()? != b.len()? {
            return Err(PyValueError::new_err(format!(
                "Chain not supported for different length Iterable. Got {} and {}.",
                a.len()?,
                b.len()?
            )));
        } else {
            for (u, d) in a.try_iter()?.zip(b.try_iter()?) {
                u?.call_method1("set_downstream", (d?,))?;
            }
        }
    }
    Ok(())
}
#[pyfunction]
fn cross_downstream(from_tasks: Obj<'_>, to_tasks: Obj<'_>) -> PyResult<()> {
    for t in from_tasks.try_iter()? {
        t?.call_method1("set_downstream", (&to_tasks,))?;
    }
    Ok(())
}
#[pyfunction(signature=(*elements))]
fn chain_linear(elements: &Bound<'_, PyTuple>) -> PyResult<()> {
    if elements.is_empty() {
        return Err(PyValueError::new_err("No tasks provided; nothing to do."));
    }
    let py = elements.py();
    let edge = py
        .import("airflow.sdk.definitions.edges")?
        .getattr("EdgeModifier")?;
    let node = mixin(py)?;
    let mut prev = py.None().into_bound(py);
    let mut linked = false;
    for elem in elements.iter() {
        if elem.is_instance(&edge)? {
            return Err(PyValueError::new_err(
                "Labels are not supported by chain_linear",
            ));
        }
        if !prev.is_none() {
            for task in prev.try_iter()? {
                task?.rshift(&elem)?;
                linked = true;
            }
        }
        prev = if elem.is_instance(&node)? {
            PyTuple::new(py, [elem])?.into_any()
        } else {
            elem
        };
    }
    if !linked {
        return Err(PyValueError::new_err(
            "No dependencies were set. Did you forget to expand with `*`?",
        ));
    }
    Ok(())
}

// A provider may already have loaded the SDK metaclass, whose decorator
// requires Python function globals that native constructors do not have.
pub(crate) fn native_constructor(func: Obj<'_>) -> PyResult<Obj<'_>> {
    Ok(Bound::new(func.py(), apply_defaults(func)?)?.into_any())
}
