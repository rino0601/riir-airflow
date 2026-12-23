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
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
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
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let shared = py.import("airflow.sdk.definitions._internal.abstractoperator")?;
    m.add("timezone", py.import("airflow.sdk.timezone")?)?;
    let builtins = py.import("builtins")?;
    m.add(
        "__all__",
        vec![
            "BaseAsyncOperator",
            "BaseOperator",
            "chain",
            "chain_linear",
            "cross_downstream",
        ],
    )?;
    exports(m)?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item(
        "__new__",
        builtins.call_method1("staticmethod", (wrap_pyfunction!(new_operator, m)?,))?,
    )?;
    ns.set_item(
        "_apply_defaults",
        builtins.call_method1("staticmethod", (wrap_pyfunction!(apply_defaults, m)?,))?,
    )?;
    let meta = builtins.call_method1(
        "type",
        (
            "BaseOperatorMeta",
            (py.import("abc")?.getattr("ABCMeta")?,),
            ns,
        ),
    )?;
    m.add("BaseOperatorMeta", &meta)?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    defaults::declare(m, &shared, &ns)?;
    declare_methods(m, &ns)?;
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
    let operator = meta.call1(("BaseOperator", (shared.getattr("AbstractOperator")?,), ns))?;
    m.add("BaseOperator", &operator)?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item("is_async", true)?;
    ns.set_item(
        "aexecute",
        method.call1((wrap_pyfunction!(unimplemented_execute, m)?,))?,
    )?;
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

#[pyfunction(signature=(cls,name,bases,namespace,/,**kwargs))]
fn new_operator<'p>(
    cls: Obj<'p>,
    name: Obj<'p>,
    bases: Obj<'p>,
    namespace: Dict<'p>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<Obj<'p>> {
    let py = cls.py();
    if let Some(func) = namespace.get_item("execute")?
        && func.is_callable()
        && !py
            .import("builtins")?
            .call_method1("getattr", (&func, "__isabstractmethod__", false))?
            .is_truthy()?
    {
        namespace.set_item(
            "execute",
            py.import(MODULE_PATH)?
                .getattr("ExecutorSafeguard")?
                .call_method1("decorator", (func,))?,
        )?;
    }
    let result = py.import("abc")?.getattr("ABCMeta")?.call_method(
        "__new__",
        (&cls, name, bases, &namespace),
        kwargs.as_ref(),
    )?;
    if namespace.contains("__init__")? {
        let init = result.getattr("__init__")?;
        if !init.hasattr("_BaseOperatorMeta__param_names")? {
            result.setattr("__init__", cls.call_method1("_apply_defaults", (init,))?)?;
        }
    }
    Ok(result)
}

fn declare_methods(m: &Bound<'_, PyModule>, ns: &Dict<'_>) -> PyResult<()> {
    let py = m.py();
    let b = py.import("builtins")?;
    let f = py.import("functools")?;
    let method = f.getattr("partialmethod")?;
    for key in [
        "_dag",
        "_logger_name",
        "_task_display_name",
        "start_trigger_args",
        "task_concurrency",
    ] {
        ns.set_item(key, py.None())?;
    }
    for key in [
        "_BaseOperator__instantiated",
        "_BaseOperator__from_mapped",
        "_lock_for_execution",
        "start_from_trigger",
        "overwrite_rtif_after_execution",
    ] {
        ns.set_item(key, false)?;
    }
    for key in [
        "template_fields",
        "template_ext",
        "deserialization_allowed_class_fields",
        "shallow_copy_attrs",
    ] {
        ns.set_item(key, PyTuple::empty(py))?;
    }
    ns.set_item(
        "_base_operator_shallow_copy_attrs",
        ("user_defined_macros", "user_defined_filters", "params"),
    )?;
    ns.set_item("template_fields_renderers", PyDict::new(py))?;
    ns.set_item("_log_config_logger_name", "airflow.task.operators")?;
    ns.set_item("ui_color", "#fff")?;
    ns.set_item("ui_fgcolor", "#000")?;
    ns.set_item(
        "dag",
        b.call_method1(
            "property",
            (wrap_pyfunction!(dag, m)?, wrap_pyfunction!(set_dag, m)?),
        )?,
    )?;
    for key in [
        "operator_class",
        "task_type",
        "task_display_name",
        "operator_name",
        "roots",
        "leaves",
        "output",
        "has_on_execute_callback",
        "has_on_failure_callback",
        "has_on_success_callback",
        "has_on_retry_callback",
        "has_on_skipped_callback",
        "has_retry_policy",
    ] {
        ns.set_item(
            key,
            b.call_method1(
                "property",
                (f.call_method1("partial", (wrap_pyfunction!(property, m)?, key))?,),
            )?,
        )?;
    }
    for (key, func) in [
        ("__setattr__", wrap_pyfunction!(assign, m)?),
        ("__repr__", wrap_pyfunction!(representation, m)?),
        ("__eq__", wrap_pyfunction!(equal, m)?),
        ("__hash__", wrap_pyfunction!(hash, m)?),
        ("__deepcopy__", wrap_pyfunction!(deepcopy, m)?),
        ("__getstate__", wrap_pyfunction!(state, m)?),
        ("add_inlets", wrap_pyfunction!(add_inlets, m)?),
        ("add_outlets", wrap_pyfunction!(add_outlets, m)?),
        ("__lt__", wrap_pyfunction!(inlet, m)?),
        ("__gt__", wrap_pyfunction!(outlet, m)?),
        ("get_dag", wrap_pyfunction!(get_dag, m)?),
        ("has_dag", wrap_pyfunction!(has_dag, m)?),
        ("unmap", wrap_pyfunction!(unmap, m)?),
        (
            "expand_start_trigger_args",
            wrap_pyfunction!(trigger_args, m)?,
        ),
        ("serialize_for_task_group", wrap_pyfunction!(serialize, m)?),
        ("on_kill", wrap_pyfunction!(noop, m)?),
        ("pre_execute", wrap_pyfunction!(noop, m)?),
        ("post_execute", wrap_pyfunction!(noop, m)?),
        (
            "_validate_start_from_trigger_kwargs",
            wrap_pyfunction!(validate_trigger, m)?,
        ),
    ] {
        ns.set_item(key, method.call1((func,))?)?;
    }
    ns.set_item("execute", wrap_pyfunction!(unimplemented_execute, m)?)?;
    ns.set_item(
        "get_serialized_fields",
        b.call_method1("classmethod", (wrap_pyfunction!(serialized, m)?,))?,
    )?;
    for (key, func) in [
        ("_convert_retry_delay", wrap_pyfunction!(delay, m)?),
        ("_convert_max_retry_delay", wrap_pyfunction!(delay, m)?),
        ("_convert_resources", wrap_pyfunction!(resources, m)?),
        ("_convert_retries", wrap_pyfunction!(parse_retries, m)?),
    ] {
        ns.set_item(key, b.call_method1("staticmethod", (func,))?)?;
    }
    Ok(())
}

#[pyfunction]
fn delay(value: Obj<'_>) -> PyResult<Obj<'_>> {
    if value.is_none() {
        Ok(value)
    } else {
        coerce_timedelta(value, None)
    }
}
#[pyfunction]
fn resources(value: Obj<'_>) -> PyResult<Obj<'_>> {
    if value.is_none()
        || value.is_instance(
            &value
                .py()
                .import("airflow.sdk.definitions.operator_resources")?
                .getattr("Resources")?,
        )?
    {
        Ok(value)
    } else {
        coerce_resources(value)
    }
}
#[pyfunction]
fn assign<'p>(task: Obj<'p>, key: &str, mut value: Obj<'p>) -> PyResult<()> {
    let py = task.py();
    let convert = format!("_convert_{key}");
    if task.hasattr(&convert)? {
        value = task.call_method1(convert, (&value,))?;
    }
    if matches!(key, "is_setup" | "is_teardown")
        && value.is_truthy()?
        && task
            .getattr(if key == "is_setup" {
                "is_teardown"
            } else {
                "is_setup"
            })?
            .is_truthy()?
    {
        return Err(PyValueError::new_err(
            "A task cannot be both setup and teardown",
        ));
    }
    py.import("builtins")?
        .getattr("object")?
        .call_method1("__setattr__", (&task, key, &value))?;
    if task.getattr("_BaseOperator__from_mapped")?.is_truthy()?
        || task.getattr("_lock_for_execution")?.is_truthy()?
    {
        return Ok(());
    }
    if let Ok(init) = task.getattr("_BaseOperator__init_kwargs")
        && init.contains(key)?
    {
        init.set_item(key, &value)?;
    }
    if task.getattr("_BaseOperator__instantiated")?.is_truthy()?
        && task.getattr("template_fields")?.contains(key)?
    {
        task.call_method1("_set_xcomargs_dependency", (key, value))?;
    }
    Ok(())
}

#[pyfunction]
fn property<'p>(name: &str, task: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = task.py();
    match name {
        "operator_class" => Ok(task.get_type().into_any()),
        "task_type" => task.get_type().getattr("__name__"),
        "operator_name" => py.import("builtins")?.call_method1(
            "getattr",
            (&task, "custom_operator_name", task.getattr("task_type")?),
        ),
        "task_display_name" => {
            let display = task.getattr("_task_display_name")?;
            if display.is_truthy()? {
                Ok(display)
            } else {
                task.getattr("task_id")
            }
        }
        "roots" | "leaves" => Ok(pyo3::types::PyList::new(py, [task])?.into_any()),
        "output" => py
            .import("airflow.sdk.definitions.xcom_arg")?
            .call_method1("XComArg", (task,)),
        _ => py
            .import("builtins")?
            .call_method1("bool", (task.getattr(&name[4..])?,)),
    }
}
#[pyfunction]
fn representation(task: Obj<'_>) -> PyResult<String> {
    Ok(format!(
        "<Task({}): {}>",
        task.getattr("task_type")?,
        task.getattr("task_id")?
    ))
}
#[pyfunction]
fn get_dag(task: Obj<'_>) -> PyResult<Obj<'_>> {
    task.getattr("_dag")
}
#[pyfunction]
fn has_dag(task: Obj<'_>) -> PyResult<bool> {
    Ok(!get_dag(task)?.is_none())
}
#[pyfunction]
fn dag(task: Obj<'_>) -> PyResult<Obj<'_>> {
    let dag = get_dag(task.clone())?;
    if dag.is_none() {
        Err(PyRuntimeError::new_err(format!(
            "Operator {task} has not been assigned to a Dag yet"
        )))
    } else {
        Ok(dag)
    }
}
#[pyfunction]
fn set_dag(task: Obj<'_>, value: Obj<'_>) -> PyResult<()> {
    task.setattr("_dag", value)
}
#[pyfunction]
fn unmap<'p>(task: Obj<'p>, resolve: Obj<'p>) -> Obj<'p> {
    let _ = resolve;
    task
}
#[pyfunction]
fn trigger_args<'p>(task: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    let _ = context;
    task.getattr("start_trigger_args")
}
#[pyfunction]
fn serialize(task: Obj<'_>) -> PyResult<(Obj<'_>, Obj<'_>)> {
    Ok((
        task.py()
            .import("airflow.sdk.api.datamodels._generated")?
            .getattr("DagAttributeTypes")?
            .getattr("OP")?,
        task.getattr("task_id")?,
    ))
}
#[pyfunction(signature=(_task,context=None,result=None))]
fn noop(_task: Obj<'_>, context: Option<Obj<'_>>, result: Option<Obj<'_>>) {
    let _ = (context, result);
}
#[pyfunction]
fn unimplemented_execute(_task: Obj<'_>, context: Obj<'_>) -> PyResult<()> {
    let _ = context;
    Err(pyo3::exceptions::PyNotImplementedError::new_err(()))
}
#[pyfunction]
fn validate_trigger(task: Obj<'_>) -> PyResult<()> {
    let args = task.getattr("start_trigger_args")?;
    if task.getattr("start_from_trigger")?.is_truthy()? && args.is_truthy()? {
        let kw = args.getattr("trigger_kwargs")?;
        if kw.is_truthy()? {
            for (key, val) in kw.cast::<PyDict>()?.iter() {
                if val.is_callable() {
                    return Err(PyValueError::new_err(format!(
                        "{} with task_id '{}' has a callable in trigger kwargs named '{key}', which is not allowed when start_from_trigger is enabled.",
                        task.get_type().name()?,
                        task.getattr("task_id")?
                    )));
                }
            }
        }
    }
    Ok(())
}
#[pyfunction]
fn serialized(cls: Obj<'_>) -> PyResult<Obj<'_>> {
    cls.getattr("_BaseOperator__serialized_fields")
}

const COMPARISON_FIELDS: &[&str] = &[
    "task_id",
    "dag_id",
    "owner",
    "email",
    "email_on_retry",
    "email_on_failure",
    "retries",
    "retry_delay",
    "retry_exponential_backoff",
    "max_retry_delay",
    "start_date",
    "end_date",
    "depends_on_past",
    "wait_for_downstream",
    "priority_weight",
    "execution_timeout",
    "has_on_execute_callback",
    "has_on_failure_callback",
    "has_on_success_callback",
    "has_on_retry_callback",
    "has_on_skipped_callback",
    "has_retry_policy",
    "do_xcom_push",
    "multiple_outputs",
    "allow_nested_operators",
    "executor",
];

#[pyfunction]
fn equal(task: Obj<'_>, other: Obj<'_>) -> PyResult<bool> {
    if !task.get_type().is(&other.get_type()) {
        return Ok(false);
    }
    for &name in COMPARISON_FIELDS {
        if !task.getattr(name)?.eq(other.getattr(name)?)? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[pyfunction]
fn hash(task: Obj<'_>) -> PyResult<isize> {
    let mut components = vec![task.get_type().into_any()];
    for &name in COMPARISON_FIELDS {
        let value = task.getattr(name)?;
        components.push(match value.hash() {
            Ok(_) => value,
            Err(e) if e.is_instance_of::<PyTypeError>(task.py()) => value.repr()?.into_any(),
            Err(e) => return Err(e),
        });
    }
    PyTuple::new(task.py(), components)?.hash()
}

#[pyfunction]
fn state(task: Obj<'_>) -> PyResult<Dict<'_>> {
    let state = task.getattr("__dict__")?.cast_into::<PyDict>()?.copy()?;
    state.call_method1("pop", ("_log", task.py().None()))?;
    Ok(state)
}

#[pyfunction]
fn deepcopy<'p>(task: Obj<'p>, memo: Dict<'p>) -> PyResult<Obj<'p>> {
    let py = task.py();
    let cls = task.get_type();
    let result = cls.call_method1("__new__", (&cls,))?;
    memo.set_item(
        py.import("builtins")?.call_method1("id", (&task,))?,
        &result,
    )?;
    let shallow = cls.getattr("shallow_copy_attrs")?;
    let base = cls.getattr("_base_operator_shallow_copy_attrs")?;
    let copy = py.import("copy")?;
    let dict = result.getattr("__dict__")?;
    for (key, value) in task.getattr("__dict__")?.cast::<PyDict>()?.iter() {
        let cloned = if shallow.contains(&key)? || base.contains(&key)? {
            copy.call_method1("copy", (value,))?
        } else {
            copy.call_method1("deepcopy", (value, &memo))?
        };
        dict.set_item(key, cloned)?;
    }
    Ok(result)
}

#[pyfunction]
fn add_inlets(task: Obj<'_>, inlets: Obj<'_>) -> PyResult<()> {
    task.getattr("inlets")?.call_method1("extend", (inlets,))?;
    Ok(())
}
#[pyfunction]
fn add_outlets(task: Obj<'_>, outlets: Obj<'_>) -> PyResult<()> {
    task.getattr("outlets")?
        .call_method1("extend", (outlets,))?;
    Ok(())
}

fn lineage<'p>(task: Obj<'p>, other: Obj<'p>, method: &str) -> PyResult<Obj<'p>> {
    let py = task.py();
    let values = if other.is_instance(&py.import("collections.abc")?.getattr("Iterable")?)? {
        py.import("builtins")?.call_method1("list", (other,))?
    } else {
        pyo3::types::PyList::new(py, [other])?.into_any()
    };
    let attrs = py.import("attrs")?;
    for value in values.try_iter()? {
        let value = value?;
        if !attrs.call_method1("has", (&value,))?.is_truthy()? {
            return Err(PyTypeError::new_err(format!(
                "{value} is not a valid lineage item"
            )));
        }
    }
    task.call_method1(method, (values,))?;
    Ok(task)
}
#[pyfunction]
fn inlet<'p>(task: Obj<'p>, other: Obj<'p>) -> PyResult<Obj<'p>> {
    lineage(task, other, "add_inlets")
}
#[pyfunction]
fn outlet<'p>(task: Obj<'p>, other: Obj<'p>) -> PyResult<Obj<'p>> {
    lineage(task, other, "add_outlets")
}
