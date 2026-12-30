//! Shared operator behavior. The SDK operator module owns the class so mapped
//! and ordinary tasks always see the same Python type and configuration.
use pyo3::{
    exceptions::{PyRuntimeError, PyTypeError, PyValueError},
    prelude::*,
    types::{PyDict, PyList, PySet, PyTuple},
};
type Obj<'p> = Bound<'p, PyAny>;

pub(super) fn install(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let conf = py.import("airflow.sdk.configuration")?.getattr("conf")?;
    let sdk = py.import("airflow.sdk")?;
    for (name, method, section, key) in [
        (
            "DEFAULT_OWNER",
            "get_mandatory_value",
            "operators",
            "default_owner",
        ),
        (
            "DEFAULT_QUEUE",
            "get_mandatory_value",
            "operators",
            "default_queue",
        ),
        ("DEFAULT_RETRIES", "getint", "core", "default_task_retries"),
        ("MAX_RETRY_DELAY", "getint", "core", "max_task_retry_delay"),
        (
            "DEFAULT_TASK_EXECUTION_TIMEOUT",
            "gettimedelta",
            "core",
            "default_task_execution_timeout",
        ),
        (
            "DEFAULT_EMAIL_ON_FAILURE",
            "getboolean",
            "email",
            "default_email_on_failure",
        ),
        (
            "DEFAULT_EMAIL_ON_RETRY",
            "getboolean",
            "email",
            "default_email_on_retry",
        ),
    ] {
        m.add(name, conf.call_method1(method, (section, key))?)?;
    }
    let delay = conf.call_method1("getint", ("core", "default_task_retry_delay"))?;
    m.add(
        "DEFAULT_RETRY_DELAY",
        py.import("datetime")?
            .call_method1("timedelta", (0, delay))?,
    )?;
    m.add(
        "DEFAULT_TRIGGER_RULE",
        sdk.getattr("TriggerRule")?.getattr("ALL_SUCCESS")?,
    )?;
    m.add(
        "DEFAULT_WEIGHT_RULE",
        sdk.call_method1(
            "WeightRule",
            (conf.call_method1("get", ("core", "default_task_weight_rule"))?,),
        )?,
    )?;
    m.add("DEFAULT_POOL_NAME", crate::local_dags::DEFAULT_POOL)?;
    m.add("DEFAULT_POOL_SLOTS", 1)?;
    m.add("DEFAULT_PRIORITY_WEIGHT", 1)?;
    m.add("DEFAULT_EXECUTOR", py.None())?;
    // Airflow 3.4.0 SDK task defaults are independent of the scheduler's
    // ignore_first_depends_on_past_by_default setting.
    m.add("DEFAULT_IGNORE_FIRST_DEPENDS_ON_PAST", false)?;
    m.add("DEFAULT_WAIT_FOR_PAST_DEPENDS_BEFORE_SKIPPING", false)?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", m.name()?)?;
    super::dag_node::bind(m, &ns)?;
    let b = py.import("builtins")?;
    let method = py.import("functools")?.getattr("partialmethod")?;
    super::setup_teardown::install_operator_context(m, &ns, &method)?;
    for (key, f) in [
        ("__init__", wrap_pyfunction!(initialize, m)?),
        ("_set_relatives", wrap_pyfunction!(relatives, m)?),
        ("as_setup", wrap_pyfunction!(as_setup, m)?),
        ("as_teardown", wrap_pyfunction!(as_teardown, m)?),
        ("iter_mapped_task_groups", wrap_pyfunction!(groups, m)?),
        (
            "get_closest_mapped_task_group",
            wrap_pyfunction!(closest, m)?,
        ),
        ("get_needs_expansion", wrap_pyfunction!(expands, m)?),
        ("iter_mapped_dependants", wrap_pyfunction!(dependants, m)?),
    ] {
        ns.set_item(key, method.call1((f,))?)?;
    }
    for key in [
        "_is_sensor",
        "_is_mapped",
        "_can_skip_downstream",
        "_is_empty",
        "is_stub",
        "is_setup",
        "is_teardown",
        "returns_dag_result",
        "is_async",
        "_on_failure_fail_dagrun",
    ] {
        ns.set_item(key, false)?;
    }
    ns.set_item("_needs_expansion", py.None())?;
    ns.set_item("operator_extra_links", PyTuple::empty(py))?;
    for (key, attr) in [
        ("node_id", "task_id"),
        ("is_mapped", "_is_mapped"),
        ("inherits_from_empty_operator", "_is_empty"),
        ("inherits_from_skipmixin", "_can_skip_downstream"),
    ] {
        ns.set_item(
            key,
            b.call_method1(
                "property",
                (py.import("operator")?.call_method1("attrgetter", (attr,))?,),
            )?,
        )?;
    }
    ns.set_item(
        "dag_id",
        b.call_method1("property", (wrap_pyfunction!(dag_id, m)?,))?,
    )?;
    ns.set_item(
        "label",
        b.call_method1("property", (wrap_pyfunction!(label, m)?,))?,
    )?;
    ns.set_item(
        "on_failure_fail_dagrun",
        b.call_method1(
            "property",
            (
                py.import("operator")?
                    .call_method1("attrgetter", ("_on_failure_fail_dagrun",))?,
                wrap_pyfunction!(set_failure, m)?,
            ),
        )?,
    )?;
    let dep = py
        .import("airflow.sdk.definitions.param")?
        .getattr("DependencyMixin")?;
    m.add(
        "AbstractOperator",
        b.call_method1(
            "type",
            ("AbstractOperator", (super::templater::class(py)?, dep), ns),
        )?,
    )
}
#[pyfunction]
fn initialize(s: Obj<'_>) -> PyResult<()> {
    for key in ["upstream_task_ids", "downstream_task_ids"] {
        s.setattr(key, PySet::empty(s.py())?)?;
    }
    Ok(())
}
#[pyfunction]
fn dag_id(s: Obj<'_>) -> PyResult<String> {
    let dag = s.call_method0("get_dag")?;
    if dag.is_none() {
        Ok(format!("adhoc_{}", s.getattr("owner")?))
    } else {
        dag.getattr("dag_id")?.extract()
    }
}
#[pyfunction]
fn label(s: Obj<'_>) -> PyResult<String> {
    let id = s.getattr("task_id")?.extract::<String>()?;
    let display = s.getattr("task_display_name")?;
    if display.is_truthy()? && display.ne(&id)? {
        return display.extract();
    }
    let group = s.getattr("task_group")?;
    if !group.is_none()
        && group.getattr("prefix_group_id")?.is_truthy()?
        && let Some(short) = id.strip_prefix(&format!("{}.", group.getattr("node_id")?))
    {
        return Ok(short.to_owned());
    }
    Ok(id)
}
#[pyfunction]
fn set_failure(s: Obj<'_>, value: Obj<'_>) -> PyResult<()> {
    if value.is(&pyo3::types::PyBool::new(s.py(), true))
        && !s.getattr("is_teardown")?.is_truthy()?
    {
        return Err(PyValueError::new_err(
            "on_failure_fail_dagrun requires a teardown task",
        ));
    }
    s.setattr("_on_failure_fail_dagrun", value)
}
#[pyfunction]
fn as_setup(s: Obj<'_>) -> PyResult<Obj<'_>> {
    s.setattr("is_setup", true)?;
    Ok(s)
}
#[pyfunction(signature=(s,*,setups=None,on_failure_fail_dagrun=None))]
fn as_teardown<'p>(
    s: Obj<'p>,
    setups: Option<Obj<'p>>,
    on_failure_fail_dagrun: Option<bool>,
) -> PyResult<Obj<'p>> {
    s.setattr("is_teardown", true)?;
    s.setattr(
        "trigger_rule",
        s.py()
            .import("airflow.sdk")?
            .getattr("TriggerRule")?
            .getattr("ALL_DONE_SETUP_SUCCESS")?,
    )?;
    if let Some(value) = on_failure_fail_dagrun {
        s.setattr("on_failure_fail_dagrun", value)?;
    }
    if let Some(tasks) = setups {
        let tasks = if tasks.is_instance(
            &s.py()
                .import("airflow.sdk.definitions.param")?
                .getattr("DependencyMixin")?,
        )? {
            PyList::new(s.py(), [tasks])?.into_any()
        } else {
            tasks
        };
        for task in tasks.try_iter()? {
            let task = task?;
            task.setattr("is_setup", true)?;
            task.call_method1("set_downstream", (&s,))?;
        }
    }
    Ok(s)
}
#[pyfunction]
fn groups(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let group = s.getattr("task_group")?;
    if group.is_none() {
        Ok(PyTuple::empty(s.py()).try_iter()?.into_any())
    } else {
        group.call_method0("iter_mapped_task_groups")
    }
}
#[pyfunction]
fn closest(s: Obj<'_>) -> PyResult<Obj<'_>> {
    s.py()
        .import("builtins")?
        .call_method1("next", (groups(s.clone())?, s.py().None()))
}
#[pyfunction]
fn expands(s: Obj<'_>) -> PyResult<bool> {
    let cached = s.getattr("_needs_expansion")?;
    if !cached.is_none() {
        return cached.is_truthy();
    }
    let result = !closest(s.clone())?.is_none();
    s.setattr("_needs_expansion", result)?;
    Ok(result)
}
#[pyfunction]
fn dependants(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let dag = s.call_method0("get_dag")?;
    if dag.is_none() {
        return Err(PyRuntimeError::new_err("Mapped dependants require a DAG"));
    }
    let found = PyList::empty(s.py());
    let id = s.getattr("node_id")?;
    let groups = s.py().import("airflow.sdk.definitions.taskgroup")?;
    let group = groups.getattr("TaskGroup")?;
    let mapped = (
        groups.getattr("MappedTaskGroup")?,
        s.py()
            .import("airflow.sdk.definitions.mappedoperator")?
            .getattr("MappedOperator")?,
    )
        .into_pyobject(s.py())?;
    let mut stack = vec![
        dag.getattr("task_group")?
            .getattr("children")?
            .call_method0("values")?
            .try_iter()?,
    ];
    while let Some(children) = stack.last_mut() {
        let Some(child) = children.next() else {
            stack.pop();
            continue;
        };
        let child = child?;
        if child.is_instance(&group)? {
            stack.push(
                child
                    .getattr("children")?
                    .call_method0("values")?
                    .try_iter()?,
            );
        }
        if child.is_instance(&mapped)? && child.getattr("upstream_task_ids")?.contains(&id)? {
            for parent in child.call_method0("iter_mapped_dependencies")?.try_iter()? {
                if parent?.getattr("node_id")?.eq(&id)? {
                    found.append(&child)?;
                    break;
                }
            }
        }
    }
    Ok(found.try_iter()?.into_any())
}
// A consumer outside a loop must wait for the gate that completes all
// iterations. Walk the Python group hierarchy without importing loop internals.
fn edge_source<'p>(source: &Obj<'p>, target: &Obj<'p>) -> PyResult<Obj<'p>> {
    let mut group = source.getattr("task_group")?;
    while !group.is_none() {
        if group.hasattr("gate_task_id")? {
            let gate = group.getattr("gate_task_id")?;
            if gate.is_none() {
                break;
            }
            let mut parent = target.getattr("task_group")?;
            while !parent.is_none() {
                if parent.is(&group) {
                    return Ok(source.clone());
                }
                parent = parent.getattr("parent_group")?;
            }
            return source.getattr("dag")?.call_method1("get_task", (gate,));
        }
        group = group.getattr("parent_group")?;
    }
    Ok(source.clone())
}

#[pyfunction(signature=(s,task_or_task_list,upstream=false,edge_modifier=None))]
fn relatives<'p>(
    s: Obj<'p>,
    task_or_task_list: Obj<'p>,
    upstream: bool,
    edge_modifier: Option<Obj<'p>>,
) -> PyResult<()> {
    let py = s.py();
    let tasks =
        if task_or_task_list.is_instance(&py.import("collections.abc")?.getattr("Sequence")?)? {
            task_or_task_list
        } else {
            PyList::new(py, [task_or_task_list])?.into_any()
        };
    let mut others = vec![];
    let mut dag = s.call_method0("get_dag")?;
    let base = py
        .import("airflow.sdk.bases.operator")?
        .getattr("AbstractOperator")?;
    for node in tasks.try_iter()? {
        let node = node?;
        let kw = PyDict::new(py);
        kw.set_item("edge_modifier", &edge_modifier)?;
        node.call_method("update_relative", (&s, !upstream), Some(&kw))?;
        for other in node
            .getattr(if upstream { "leaves" } else { "roots" })?
            .try_iter()?
        {
            let other = other?;
            if !other.is_instance(&base)? {
                return Err(PyTypeError::new_err("Expected an operator"));
            }
            let assigned = other.call_method0("get_dag")?;
            if !assigned.is_none() {
                if !dag.is_none() && !assigned.is(&dag) {
                    return Err(PyRuntimeError::new_err("Tasks belong to different DAGs"));
                }
                dag = assigned;
            }
            others.push(other);
        }
    }
    if dag.is_none() {
        return Err(PyValueError::new_err(
            "At least one task must belong to a DAG",
        ));
    }
    if !s.call_method0("has_dag")?.is_truthy()? {
        s.setattr("dag", &dag)?;
    }
    for other in others {
        if !other.call_method0("has_dag")?.is_truthy()? {
            dag.call_method1("add_task", (&other,))?;
        }
        let (source, target) = if upstream { (&other, &s) } else { (&s, &other) };
        let source = edge_source(source, target)?;
        let left = source.getattr("node_id")?;
        let right = target.getattr("node_id")?;
        source
            .getattr("downstream_task_ids")?
            .call_method1("add", (&right,))?;
        target
            .getattr("upstream_task_ids")?
            .call_method1("add", (&left,))?;
        if let Some(edge) = &edge_modifier {
            edge.call_method1("add_edge_info", (&dag, left, right))?;
        }
    }
    Ok(())
}
