use pyo3::{
    exceptions::{PyFileNotFoundError, PyKeyError, PyRuntimeError, PyValueError},
    prelude::*,
    types::{IntoPyDict, PyDict, PyList, PySet, PyString},
};
use std::collections::{HashSet, VecDeque};

mod graph;
pub const MODULE_PATH: &str = "airflow.sdk.definitions.taskgroup";
const CONTEXT: &str = "airflow.sdk.definitions._internal.contextmanager";
const NODE: &str = "airflow.sdk.definitions._internal.node";
type Obj<'p> = Bound<'p, PyAny>;

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    m.add("_riir_exec_module", wrap_pyfunction!(initialize, &m)?)?;
    Ok(m)
}

#[pyfunction]
fn initialize(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let attrs = py.import("attrs")?;
    let builtins = py.import("builtins")?;
    let method = py.import("functools")?.getattr("partialmethod")?;
    let property = builtins.getattr("property")?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    macro_rules! field {
        ($name:literal, $($key:literal => $value:expr),* $(,)?) => {{
            let options = PyDict::new(py);
            $(options.set_item($key, $value)?;)*
            ns.set_item($name, attrs.call_method("field", (), Some(&options))?)?;
        }};
    }
    let string = attrs
        .getattr("validators")?
        .call_method1("instance_of", (py.get_type::<PyString>(),))?;
    field!(
        "_group_id",
        "alias" => "group_id",
        "validator" => wrap_pyfunction!(validate_id, m)?,
    );
    field!("group_display_name", "default" => "", "validator" => &string);
    field!("prefix_group_id", "default" => true);
    field!("parent_group", "factory" => wrap_pyfunction!(default_parent, m)?);
    field!(
        "dag",
        "default" => attrs.call_method1("Factory", (wrap_pyfunction!(default_dag, m)?, true))?,
        "validator" => wrap_pyfunction!(validate_dag, m)?,
    );
    field!(
        "default_args",
        "factory" => py.get_type::<PyDict>(), "converter" => py.import("copy")?.getattr("deepcopy")?,
    );
    field!("tooltip", "default" => "", "validator" => &string);
    field!("doc_md", "default" => py.None(), "converter" => wrap_pyfunction!(markdown, m)?);
    field!("children", "factory" => py.get_type::<PyDict>(), "init" => false);
    for key in [
        "upstream_group_ids",
        "downstream_group_ids",
        "upstream_task_ids",
        "downstream_task_ids",
    ] {
        let opts = PyDict::new(py);
        opts.set_item("factory", py.get_type::<PySet>())?;
        opts.set_item("init", false)?;
        ns.set_item(key, attrs.call_method("field", (), Some(&opts))?)?;
    }
    field!(
        "used_group_ids",
        "default" => attrs.call_method1("Factory", (wrap_pyfunction!(used_ids, m)?, true))?,
        "init" => false,
        "on_setattr" => attrs.getattr("setters")?.getattr("frozen")?,
    );
    field!("ui_color", "default" => "CornflowerBlue", "validator" => &string);
    field!("ui_fgcolor", "default" => "#000", "validator" => &string);
    field!("add_suffix_on_collision", "default" => false);
    use graph::*;
    for (name, f) in [
        ("__attrs_post_init__", wrap_pyfunction!(register, m)?),
        ("__enter__", wrap_pyfunction!(enter, m)?),
        ("__exit__", wrap_pyfunction!(exit, m)?),
        ("__iter__", wrap_pyfunction!(iterate, m)?),
        ("add", wrap_pyfunction!(add, m)?),
        ("_remove", wrap_pyfunction!(remove, m)?),
        ("child_id", wrap_pyfunction!(child_id, m)?),
        ("get_task_group_dict", wrap_pyfunction!(group_dict, m)?),
        ("has_task", wrap_pyfunction!(has_task, m)?),
        ("iter_tasks", wrap_pyfunction!(iter_tasks, m)?),
        ("get_child_by_label", wrap_pyfunction!(by_label, m)?),
        ("__getitem__", wrap_pyfunction!(getitem, m)?),
        ("serialize_for_task_group", wrap_pyfunction!(serialize, m)?),
        (
            "iter_mapped_task_groups",
            wrap_pyfunction!(mapped_groups, m)?,
        ),
        ("get_roots", wrap_pyfunction!(get_roots, m)?),
        ("get_leaves", wrap_pyfunction!(get_leaves, m)?),
        ("update_relative", wrap_pyfunction!(update_relative, m)?),
        ("_set_relatives", wrap_pyfunction!(set_relatives, m)?),
        (
            "hierarchical_alphabetical_sort",
            wrap_pyfunction!(alphabetical, m)?,
        ),
        ("topological_sort", wrap_pyfunction!(topological, m)?),
        ("_find_dependency_cycles", wrap_pyfunction!(cycles, m)?),
    ] {
        ns.set_item(name, method.call1((f,))?)?;
    }
    for (name, f) in [
        ("node_id", wrap_pyfunction!(node_id, m)?),
        ("group_id", wrap_pyfunction!(group_id, m)?),
        ("is_root", wrap_pyfunction!(is_root, m)?),
        ("label", wrap_pyfunction!(label, m)?),
        ("upstream_join_id", wrap_pyfunction!(upstream_join, m)?),
        ("downstream_join_id", wrap_pyfunction!(downstream_join, m)?),
        ("roots", wrap_pyfunction!(roots, m)?),
        ("leaves", wrap_pyfunction!(leaves, m)?),
    ] {
        ns.set_item(name, property.call1((f,))?)?;
    }
    ns.set_item(
        "task_group",
        property.call1((
            wrap_pyfunction!(parent, m)?,
            wrap_pyfunction!(set_parent, m)?,
        ))?,
    )?;
    ns.set_item(
        "create_root",
        builtins.call_method1("classmethod", (wrap_pyfunction!(create_root, m)?,))?,
    )?;
    let mixin = py
        .import("airflow.sdk._shared.dagnode.node")?
        .getattr("TaskGroupMixin")?;
    let node = py.import(NODE)?.getattr("DAGNode")?;
    let class = builtins.call_method1("type", ("TaskGroup", (mixin, node), ns))?;
    let opts = [("repr", false), ("auto_attribs", false)].into_py_dict(py)?;
    let group = attrs.call_method("define", (class,), Some(&opts))?;
    m.add("TaskGroup", &group)?;
    let mapped = PyDict::new(py);
    mapped.set_item("__module__", MODULE_PATH)?;
    mapped.set_item(
        "_expand_input",
        attrs.call_method(
            "field",
            (),
            Some(&[("alias", "expand_input")].into_py_dict(py)?),
        )?,
    )?;
    mapped.set_item(
        "iter_mapped_dependencies",
        method.call1((wrap_pyfunction!(mapped_dependencies, m)?,))?,
    )?;
    let class = builtins.call_method1("type", ("MappedTaskGroup", (group,), mapped))?;
    opts.set_item("kw_only", true)?;
    m.add(
        "MappedTaskGroup",
        attrs.call_method("define", (class,), Some(&opts))?,
    )
}

fn context(py: Python<'_>) -> PyResult<Obj<'_>> {
    py.import(CONTEXT)?.getattr("TaskGroupContext")
}

fn is_group(node: &Obj<'_>) -> PyResult<bool> {
    node.is_instance(&node.py().import(MODULE_PATH)?.getattr("TaskGroup")?)
}

fn is_mapped(node: &Obj<'_>) -> PyResult<bool> {
    node.is_instance(&node.py().import(MODULE_PATH)?.getattr("MappedTaskGroup")?)
}

fn error<'p>(py: Python<'p>, name: &str, args: impl pyo3::call::PyCallArgs<'p>) -> PyResult<PyErr> {
    Ok(PyErr::from_value(
        py.import("airflow.sdk.exceptions")?
            .call_method1(name, args)?,
    ))
}

#[pyfunction]
fn default_parent(py: Python<'_>) -> PyResult<Obj<'_>> {
    context(py)?.call_method0("get_current")
}

#[pyfunction]
fn default_dag(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let p = s.getattr("parent_group")?;
    if p.is_none() {
        s.py()
            .import(CONTEXT)?
            .getattr("DagContext")?
            .call_method0("get_current")
    } else {
        p.getattr("dag")
    }
}

#[pyfunction]
fn used_ids(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let p = s.getattr("parent_group")?;
    if p.is_none() {
        Ok(PySet::empty(s.py())?.into_any())
    } else {
        p.getattr("used_group_ids")
    }
}

#[pyfunction]
fn validate_id(_s: Obj<'_>, _attr: Obj<'_>, id: Obj<'_>) -> PyResult<()> {
    if !id.is_none() {
        id.py()
            .import(NODE)?
            .call_method1("validate_group_key", (id,))?;
    }
    Ok(())
}

#[pyfunction]
fn validate_dag(_s: Obj<'_>, _attr: Obj<'_>, dag: Obj<'_>) -> PyResult<()> {
    if !dag.is_truthy()? {
        return Err(PyRuntimeError::new_err(
            "TaskGroup can only be used inside a dag",
        ));
    }
    Ok(())
}

#[pyfunction]
fn markdown(doc: Obj<'_>) -> PyResult<Obj<'_>> {
    if !doc.is_none() && doc.call_method1("endswith", (".md",))?.is_truthy()? {
        let py = doc.py();
        match py
            .import("pathlib")?
            .call_method1("Path", (&doc,))?
            .call_method0("read_text")
        {
            Err(e) if e.is_instance_of::<PyFileNotFoundError>(py) => (),
            result => return result,
        }
    }
    Ok(doc)
}

#[pyfunction]
fn create_root<'p>(cls: Obj<'p>, dag: Obj<'p>) -> PyResult<Obj<'p>> {
    let opts = PyDict::new(cls.py());
    opts.set_item("dag", dag)?;
    opts.set_item("parent_group", cls.py().None())?;
    cls.call((cls.py().None(),), Some(&opts))
}

#[pyfunction]
fn register(s: Obj<'_>) -> PyResult<()> {
    let py = s.py();
    let used = s.getattr("used_group_ids")?;
    let id = s.getattr("_group_id")?;
    if !id.is_none() && used.contains(s.getattr("group_id")?)? {
        if !s.getattr("add_suffix_on_collision")?.is_truthy()? {
            return Err(error(
                py,
                "DuplicateTaskIdFound",
                (format!("group_id '{id}' has already been added to the DAG"),),
            )?);
        }
        let name = id.extract::<String>()?;
        let base = name
            .rsplit_once("__")
            .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .map_or(name.as_str(), |(base, _)| base);
        let prefix = format!("{base}__");
        let mut max = None;
        for item in used.try_iter()? {
            let item = item?;
            if !item.is_none()
                && let Some(n) = item
                    .extract::<String>()?
                    .strip_prefix(&prefix)
                    .and_then(|n| n.parse::<u64>().ok())
            {
                max = Some(max.unwrap_or(0).max(n));
            }
        }
        let next = match max {
            Some(n) => format!("{prefix}{}", u128::from(n) + 1),
            None => format!("{name}__1"),
        };
        s.setattr("_group_id", next)?;
    }
    if id.is_truthy()? && s.getattr("parent_group")?.is_none() {
        s.setattr("parent_group", s.getattr("dag")?.getattr("task_group")?)?;
    }
    let parent = s.getattr("parent_group")?;
    if !parent.is_none() {
        parent.call_method1("add", (&s,))?;
        let defaults = parent.getattr("default_args")?;
        if defaults.is_truthy()? {
            let merged = defaults.call_method0("copy")?;
            merged.call_method1("update", (s.getattr("default_args")?,))?;
            s.setattr("default_args", merged)?;
        }
    }
    if id.is_truthy()? {
        for key in ["group_id", "downstream_join_id", "upstream_join_id"] {
            used.call_method1("add", (s.getattr(key)?,))?;
        }
    }
    Ok(())
}

#[pyfunction]
fn node_id(s: Obj<'_>) -> PyResult<Obj<'_>> {
    s.getattr("group_id")
}

#[pyfunction]
fn is_root(s: Obj<'_>) -> PyResult<bool> {
    Ok(!s.getattr("_group_id")?.is_truthy()?)
}

#[pyfunction]
fn parent(s: Obj<'_>) -> PyResult<Obj<'_>> {
    s.getattr("parent_group")
}

#[pyfunction]
fn set_parent(s: Obj<'_>, value: Obj<'_>) -> PyResult<()> {
    s.setattr("parent_group", value)
}

#[pyfunction]
fn group_id(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let id = s.getattr("_group_id")?;
    let parent = s.getattr("parent_group")?;
    if id.is_truthy()?
        && !parent.is_none()
        && parent.getattr("prefix_group_id")?.is_truthy()?
        && parent.getattr("_group_id")?.is_truthy()?
    {
        return parent.call_method1("child_id", (id,));
    }
    Ok(id)
}

#[pyfunction]
fn label(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let display = s.getattr("group_display_name")?;
    if display.is_truthy()? {
        Ok(display)
    } else {
        s.getattr("_group_id")
    }
}

#[pyfunction]
fn child_id<'p>(s: Obj<'p>, label: Obj<'p>) -> PyResult<Obj<'p>> {
    if s.getattr("prefix_group_id")?.is_truthy()? {
        let id = s.getattr("group_id")?;
        if id.is_truthy()? {
            return Ok(PyString::new(s.py(), &format!("{id}.{label}")).into_any());
        }
    }
    Ok(label)
}

#[pyfunction]
fn upstream_join(s: Obj<'_>) -> PyResult<String> {
    Ok(format!("{}.upstream_join_id", s.getattr("group_id")?))
}

#[pyfunction]
fn downstream_join(s: Obj<'_>) -> PyResult<String> {
    Ok(format!("{}.downstream_join_id", s.getattr("group_id")?))
}

#[pyfunction]
fn add<'p>(s: Obj<'p>, task: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = s.py();
    let old = task.getattr("task_group")?;
    if !old.is_none() && old.ne(&s)? {
        if context(py)?.getattr("active")?.is_truthy()? {
            old.getattr("children")?
                .call_method1("pop", (task.getattr("node_id")?, py.None()))?;
        } else if task.is_instance(
            &py.import("airflow.sdk.definitions._internal.abstractoperator")?
                .getattr("AbstractOperator")?,
        )? {
            return Err(error(
                py,
                "TaskAlreadyInTaskGroup",
                (
                    task.getattr("node_id")?,
                    old.getattr("node_id")?,
                    s.getattr("node_id")?,
                ),
            )?);
        }
    }
    task.setattr(
        "task_group",
        py.import("weakref")?.call_method1("proxy", (&s,))?,
    )?;
    let key = task.getattr("node_id")?;
    let children = s.getattr("children")?;
    if children.contains(&key)? {
        let kind = if task.hasattr("task_id")? {
            "Task"
        } else {
            "Task Group"
        };
        return Err(error(
            py,
            "DuplicateTaskIdFound",
            (format!(
                "{kind} id '{key}' has already been added to the Dag"
            ),),
        )?);
    }
    if is_group(&task)? {
        let dag = s.getattr("dag")?;
        let other = task.getattr("dag")?;
        if !other.is_none() && !dag.is(&other) {
            return Err(PyValueError::new_err((
                "Cannot mix TaskGroups from different Dags: %s and %s",
                dag.unbind(),
                other.unbind(),
            )));
        }
        task.setattr("dag", dag)?;
        if task.getattr("children")?.is_truthy()? {
            return Err(PyValueError::new_err("Cannot add a non-empty TaskGroup"));
        }
    }
    children.set_item(key, &task)?;
    Ok(task)
}

#[pyfunction]
fn remove(s: Obj<'_>, task: Obj<'_>) -> PyResult<()> {
    let key = task.getattr("node_id")?;
    let children = s.getattr("children")?;
    if !children.contains(&key)? {
        return Err(PyKeyError::new_err(format!(
            "Node id {} not part of this task group",
            key.repr()?
        )));
    }
    s.getattr("used_group_ids")?
        .call_method1("remove", (&key,))?;
    children.del_item(key)
}

#[pyfunction]
fn enter(s: Obj<'_>) -> PyResult<Obj<'_>> {
    context(s.py())?.call_method1("push", (&s,))?;
    Ok(s)
}

#[pyfunction]
fn exit(s: Obj<'_>, _type: Obj<'_>, _value: Obj<'_>, _tb: Obj<'_>) -> PyResult<()> {
    if is_mapped(&s)? {
        for pair in s
            .getattr("_expand_input")?
            .call_method0("iter_references")?
            .try_iter()?
        {
            s.call_method1("set_upstream", (pair?.get_item(0)?,))?;
        }
    }
    context(s.py())?.call_method0("pop")?;
    Ok(())
}

fn children<'p>(s: &Obj<'p>) -> PyResult<Obj<'p>> {
    s.getattr("children")?.call_method0("values")
}

fn iterator<'p>(py: Python<'p>, items: Vec<Obj<'p>>) -> PyResult<Obj<'p>> {
    Ok(PyList::new(py, items)?.try_iter()?.into_any())
}

#[pyfunction]
fn iterate(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = s.py();
    let mut tasks = Vec::new();
    let mapped = is_mapped(&s)?;
    for child in children(&s)?.try_iter()? {
        let child = child?;
        if mapped
            && child.hasattr("trigger_rule")?
            && child.getattr("trigger_rule")?.eq(py
                .import("airflow.sdk")?
                .getattr("TriggerRule")?
                .getattr("ALWAYS")?)?
        {
            return Err(PyValueError::new_err(
                "Task-generated mapping within a mapped task group is not allowed with trigger rule 'always'",
            ));
        }
        if is_group(&child)? {
            for task in child.try_iter()? {
                tasks.push(task?);
            }
        } else {
            tasks.push(child);
        }
    }
    iterator(py, tasks)
}

#[pyfunction]
fn iter_tasks(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = s.py();
    let operator = py
        .import("airflow.sdk.definitions._internal.abstractoperator")?
        .getattr("AbstractOperator")?;
    let mut queue = VecDeque::from([s]);
    let mut tasks = Vec::new();
    while let Some(group) = queue.pop_front() {
        for child in children(&group)?.try_iter()? {
            let child = child?;
            if child.is_instance(&operator)? {
                tasks.push(child);
            } else if is_group(&child)? {
                queue.push_back(child);
            } else {
                return Err(PyValueError::new_err(format!(
                    "Encountered a DAGNode that is not a TaskGroup or an AbstractOperator: {}.{}",
                    child.get_type().getattr("__module__")?,
                    child.get_type()
                )));
            }
        }
    }
    iterator(py, tasks)
}

#[pyfunction]
fn group_dict(s: Obj<'_>) -> PyResult<Bound<'_, PyDict>> {
    let groups = PyDict::new(s.py());
    let mut pending = vec![s];
    while let Some(group) = pending.pop() {
        groups.set_item(group.getattr("group_id")?, &group)?;
        let start = pending.len();
        for child in children(&group)?.try_iter()? {
            let child = child?;
            if is_group(&child)? {
                pending.push(child);
            }
        }
        pending[start..].reverse();
    }
    Ok(groups)
}

#[pyfunction]
fn has_task(s: Obj<'_>, task: Obj<'_>) -> PyResult<bool> {
    let id = task.getattr("task_id")?;
    for (_, group) in group_dict(s)? {
        if group.getattr("children")?.contains(&id)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[pyfunction]
fn by_label<'p>(s: Obj<'p>, label: Obj<'p>) -> PyResult<Obj<'p>> {
    s.getattr("children")?
        .get_item(s.call_method1("child_id", (label,))?)
}

#[pyfunction]
fn getitem<'p>(s: Obj<'p>, label: Obj<'p>) -> PyResult<Obj<'p>> {
    match s.call_method1("get_child_by_label", (&label,)) {
        Err(e) if e.is_instance_of::<PyKeyError>(s.py()) => Err(error(
            s.py(),
            "NodeNotFound",
            (format!("Task {} not found", label.repr()?),),
        )?),
        result => result,
    }
}

#[pyfunction]
fn serialize(s: Obj<'_>) -> PyResult<(Obj<'_>, Obj<'_>)> {
    let py = s.py();
    Ok((
        py.import("airflow.sdk.api.datamodels._generated")?
            .getattr("DagAttributeTypes")?
            .getattr("TASK_GROUP")?,
        py.import("airflow.serialization.serialized_objects")?
            .getattr("TaskGroupSerialization")?
            .call_method1("serialize_task_group", (s,))?,
    ))
}

#[pyfunction]
fn mapped_groups(mut s: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = s.py();
    let mut groups = vec![];
    while !s.is_none() {
        if is_mapped(&s)? {
            groups.push(s.clone());
        }
        s = s.getattr("parent_group")?;
    }
    iterator(py, groups)
}

#[pyfunction]
fn mapped_dependencies(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = s.py();
    let refs = py
        .import(crate::xcom_arg::MODULE_PATH)?
        .getattr("XComArg")?
        .call_method1("iter_xcom_references", (s.getattr("_expand_input")?,))?;
    let mut dependencies = vec![];
    for pair in refs.try_iter()? {
        dependencies.push(pair?.get_item(0)?);
    }
    iterator(py, dependencies)
}
