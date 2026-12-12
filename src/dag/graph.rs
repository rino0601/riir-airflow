use super::*;
use std::collections::{HashMap, HashSet};

#[pyfunction]
pub(super) fn tasks(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    dag.py()
        .import("builtins")?
        .call_method1("list", (dag.getattr("task_dict")?.call_method0("values")?,))
}
#[pyfunction]
pub(super) fn set_tasks(_dag: Obj<'_>, _val: Obj<'_>) -> PyResult<()> {
    Err(PyAttributeError::new_err(
        "DAG.tasks can not be modified. Use dag.add_task() instead.",
    ))
}
#[pyfunction]
pub(super) fn task_ids(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    dag.py()
        .import("builtins")?
        .call_method1("list", (dag.getattr("task_dict")?,))
}
#[pyfunction]
pub(super) fn task_group_dict(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    let groups = dag
        .getattr("task_group")?
        .call_method0("get_task_group_dict")?;
    groups.call_method1("pop", (dag.py().None(), dag.py().None()))?;
    Ok(groups)
}
#[pyfunction]
pub(super) fn has_task(dag: Obj<'_>, task_id: Obj<'_>) -> PyResult<bool> {
    dag.getattr("task_dict")?.contains(task_id)
}
#[pyfunction]
pub(super) fn has_task_group(dag: Obj<'_>, task_group_id: Obj<'_>) -> PyResult<bool> {
    dag.getattr("task_group_dict")?.contains(task_group_id)
}
#[pyfunction]
pub(super) fn get_task<'p>(dag: Obj<'p>, task_id: Obj<'p>) -> PyResult<Obj<'p>> {
    let tasks = dag.getattr("task_dict")?;
    if tasks.contains(&task_id)? {
        return tasks.get_item(task_id);
    }
    Err(exception(
        dag.py(),
        "TaskNotFound",
        format!("Task {task_id} not found"),
    )?)
}
#[pyfunction]
pub(super) fn __getitem__<'p>(dag: Obj<'p>, node_id: Obj<'p>) -> PyResult<Obj<'p>> {
    for key in ["task_dict", "task_group_dict"] {
        let nodes = dag.getattr(key)?;
        if nodes.contains(&node_id)? {
            return nodes.get_item(node_id);
        }
    }
    Err(exception(
        dag.py(),
        "NodeNotFound",
        format!("Task or group {} not found", node_id.repr()?),
    )?)
}
#[pyfunction]
pub(super) fn task(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = dag.py();
    let kw = PyDict::new(py);
    kw.set_item("dag", dag)?;
    attr(py, "functools", "partial")?.call(
        (attr(py, "airflow.sdk.definitions.decorators", "task")?,),
        Some(&kw),
    )
}
#[pyfunction]
pub(super) fn add_task(dag: Obj<'_>, task: Obj<'_>) -> PyResult<()> {
    let py = dag.py();
    for name in ["start_date", "end_date"] {
        let date = dag.getattr(name)?;
        let current = task.getattr(name)?;
        if current.is_none()
            || (!date.is_none()
                && if name == "start_date" {
                    date.gt(&current)?
                } else {
                    date.lt(&current)?
                })
        {
            task.setattr(name, date)?;
        }
    }
    let mut id = task.getattr("node_id")?;
    if !task.getattr("task_group")?.is_truthy()? {
        let group = attr(py, CONTEXT, "TaskGroupContext")?.call_method1("get_current", (&dag,))?;
        if group.is_truthy()? {
            id = group.call_method1("child_id", (id,))?;
            group.call_method1("add", (&task,))?;
        }
    }
    let used = dag.getattr("task_group")?.getattr("used_group_ids")?;
    let tasks = dag.getattr("task_dict")?;
    if used.contains(&id)? || (tasks.contains(&id)? && !tasks.get_item(&id)?.is(&task)) {
        return Err(exception(
            py,
            "DuplicateTaskIdFound",
            format!("Task id '{id}' has already been added to the DAG"),
        )?);
    }
    tasks.set_item(&id, &task)?;
    task.setattr("dag", &dag)?;
    used.call_method1("add", (id,))?;
    let kw = PyDict::new(py);
    kw.set_item("fail_fast", dag.getattr("fail_fast")?)?;
    kw.set_item("trigger_rule", task.getattr("trigger_rule")?)?;
    attr(
        py,
        "airflow.sdk.exceptions",
        "FailFastDagInvalidTriggerRule",
    )?
    .call_method("check", (), Some(&kw))?;
    Ok(())
}
#[pyfunction]
pub(super) fn add_tasks(dag: Obj<'_>, tasks: Obj<'_>) -> PyResult<()> {
    for t in tasks.try_iter()? {
        dag.call_method1("add_task", (t?,))?;
    }
    Ok(())
}
#[pyfunction]
pub(super) fn _remove_task(dag: Obj<'_>, task_id: Obj<'_>) -> PyResult<()> {
    let task = dag.getattr("task_dict")?.call_method1("pop", (task_id,))?;
    let group = task.getattr("task_group")?;
    if group.is_truthy()? {
        group.call_method1("_remove", (task,))?;
    }
    Ok(())
}
#[pyfunction]
pub(super) fn set_dependency(
    dag: Obj<'_>,
    upstream_task_id: Obj<'_>,
    downstream_task_id: Obj<'_>,
) -> PyResult<()> {
    dag.call_method1("get_task", (upstream_task_id,))?
        .call_method1(
            "set_downstream",
            (dag.call_method1("get_task", (downstream_task_id,))?,),
        )?;
    Ok(())
}
fn filtered<'p>(dag: Obj<'p>, name: &str, expected: bool) -> PyResult<Vec<Obj<'p>>> {
    let mut result = vec![];
    for t in dag.getattr("tasks")?.try_iter()? {
        let t = t?;
        if t.getattr(name)?.is_truthy()? == expected {
            result.push(t)
        }
    }
    Ok(result)
}
#[pyfunction]
pub(super) fn roots(dag: Obj<'_>) -> PyResult<Vec<Obj<'_>>> {
    filtered(dag, "upstream_list", false)
}
#[pyfunction]
pub(super) fn leaves(dag: Obj<'_>) -> PyResult<Vec<Obj<'_>>> {
    filtered(dag, "downstream_list", false)
}
#[pyfunction]
pub(super) fn teardowns(dag: Obj<'_>) -> PyResult<Vec<Obj<'_>>> {
    filtered(dag, "is_teardown", true)
}
#[pyfunction]
pub(super) fn tasks_upstream_of_teardowns(dag: Obj<'_>) -> PyResult<Vec<Obj<'_>>> {
    let mut result = vec![];
    for t in teardowns(dag)? {
        for parent in t.getattr("upstream_list")?.try_iter()? {
            let parent = parent?;
            if !parent.getattr("is_teardown")?.is_truthy()? {
                result.push(parent)
            }
        }
    }
    Ok(result)
}
#[pyfunction]
pub(super) fn folder(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    dag.py()
        .import("os.path")?
        .call_method1("dirname", (dag.getattr("fileloc")?,))
}
#[pyfunction]
pub(super) fn owner(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    let owners = PySet::empty(dag.py())?;
    for t in dag.getattr("tasks")?.try_iter()? {
        owners.add(t?.getattr("owner")?)?;
    }
    PyString::new(dag.py(), ", ").call_method1("join", (owners,))
}
#[pyfunction]
pub(super) fn resolve_template_files(dag: Obj<'_>) -> PyResult<()> {
    for t in dag.getattr("tasks")?.try_iter()? {
        let t = t?;
        if t.hasattr("resolve_template_files")? {
            t.call_method0("resolve_template_files")?;
        }
    }
    Ok(())
}
#[pyfunction(signature=(dag,*,force_sandboxed=false))]
pub(super) fn get_template_env(dag: Obj<'_>, force_sandboxed: bool) -> PyResult<Obj<'_>> {
    let py = dag.py();
    let kw = PyDict::new(py);
    let path = PyList::new(py, [dag.getattr("folder")?])?;
    let extra = dag.getattr("template_searchpath")?;
    if extra.is_truthy()? {
        path.call_method1("extend", (extra,))?;
    }
    kw.set_item("searchpath", path)?;
    kw.set_item(
        "native",
        !force_sandboxed && dag.getattr("render_template_as_native_obj")?.is_truthy()?,
    )?;
    for name in [
        "template_undefined",
        "jinja_environment_kwargs",
        "user_defined_macros",
        "user_defined_filters",
    ] {
        kw.set_item(name, dag.getattr(name)?)?;
    }
    attr(
        py,
        "airflow.sdk.definitions._internal.templater",
        "create_template_env",
    )?
    .call((), Some(&kw))
}
#[pyfunction]
pub(super) fn get_edge_info<'p>(
    dag: Obj<'p>,
    upstream_task_id: Obj<'p>,
    downstream_task_id: Obj<'p>,
) -> PyResult<Obj<'p>> {
    let empty = PyDict::new(dag.py());
    dag.getattr("edge_info")?
        .call_method1("get", (upstream_task_id, &empty))?
        .call_method1("get", (downstream_task_id, empty))
}
#[pyfunction]
pub(super) fn set_edge_info(
    dag: Obj<'_>,
    upstream_task_id: Obj<'_>,
    downstream_task_id: Obj<'_>,
    info: Obj<'_>,
) -> PyResult<()> {
    dag.getattr("edge_info")?
        .call_method1("setdefault", (upstream_task_id, PyDict::new(dag.py())))?
        .set_item(downstream_task_id, info)
}
#[pyfunction]
pub(super) fn topological_sort(dag: Obj<'_>) -> PyResult<Bound<'_, PyTuple>> {
    fn visit<'p>(group: Obj<'p>, cls: &Obj<'p>, out: &mut Vec<Obj<'p>>) -> PyResult<()> {
        for child in group.call_method0("topological_sort")?.try_iter()? {
            let child = child?;
            if child.is_instance(cls)? {
                visit(child, cls, out)?;
            } else {
                out.push(child)
            }
        }
        Ok(())
    }
    let py = dag.py();
    let mut result = vec![];
    visit(
        dag.getattr("task_group")?,
        &attr(py, "airflow.sdk.definitions.taskgroup", "TaskGroup")?,
        &mut result,
    )?;
    PyTuple::new(py, result)
}
#[pyfunction]
pub(super) fn check_cycle(dag: Obj<'_>) -> PyResult<()> {
    let py = dag.py();
    let mut edges = HashMap::new();
    let mut ids = vec![];
    for (key, t) in dag.getattr("task_dict")?.cast::<PyDict>()?.iter() {
        let id = key.extract::<String>()?;
        ids.push(id.clone());
        edges.insert(
            id,
            t.getattr("downstream_task_ids")?
                .try_iter()?
                .map(|id| id?.extract::<String>())
                .collect::<PyResult<Vec<_>>>()?,
        );
    }
    let mut active = HashSet::new();
    let mut done = HashSet::new();
    for id in &ids {
        let mut stack = vec![(id, 0)];
        while let Some((node, i)) = stack.pop() {
            if done.contains(node) {
                continue;
            }
            active.insert(node);
            if let Some(next) = edges.get(node).and_then(|e| e.get(i)) {
                if active.contains(next) {
                    return Err(exception(
                        py,
                        "AirflowDagCycleException",
                        format!(
                            "Cycle detected in Dag: {}. Faulty task: {node}",
                            dag.getattr("dag_id")?
                        ),
                    )?);
                }
                stack.push((node, i + 1));
                stack.push((next, 0));
            } else {
                active.remove(node);
                done.insert(node);
            }
        }
    }
    let groups = dag
        .getattr("task_group")?
        .call_method0("get_task_group_dict")?;
    if groups.len()? > 1 {
        let kw = PyDict::new(py);
        kw.set_item("group_dict", &groups)?;
        let mut cycles = vec![];
        for g in groups.call_method0("values")?.try_iter()? {
            for cycle in g?
                .call_method("_find_dependency_cycles", (), Some(&kw))?
                .try_iter()?
            {
                let members = cycle?.extract::<Vec<String>>()?;
                let n = members.len();
                if n > 5 {
                    cycles.push(format!("{} and {} more", members[..5].join(", "), n - 5))
                } else if n > 1 {
                    cycles.push(format!(
                        "{} and {}",
                        members[..n - 1].join(", "),
                        members[n - 1]
                    ))
                }
            }
        }
        if !cycles.is_empty() {
            let extra = cycles.len().saturating_sub(10);
            cycles.truncate(10);
            let note = if extra > 0 {
                format!(
                    " ({extra} more cycle{} not listed)",
                    if extra > 1 { "s" } else { "" }
                )
            } else {
                String::new()
            };
            let message = format!(
                "Dag '{}': {} depend on each other in a cycle{note}. Cyclic TaskGroup \
                 dependencies are deprecated and will fail Dag parsing in Airflow 3.5. See \
                 \"Cyclic TaskGroup dependencies\" in the docs.",
                dag.getattr("dag_id")?,
                cycles.join("; ")
            );
            let category = attr(
                py,
                "airflow.sdk.exceptions",
                "TaskGroupCycleDeprecationWarning",
            )?;
            py.import("warnings")?
                .call_method1("warn", (message, category, 3))?;
        }
    }
    Ok(())
}
#[pyfunction]
pub(super) fn __deepcopy__<'p>(dag: Obj<'p>, memo: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = dag.py();
    let cls = dag.get_type();
    let result = cls.call_method1("__new__", (&cls,))?;
    memo.set_item(attr(py, "builtins", "id")?.call1((&dag,))?, &result)?;
    let copy = attr(py, "copy", "deepcopy")?;
    let dst = result.getattr("__dict__")?;
    for (k, v) in dag.getattr("__dict__")?.cast::<PyDict>()?.iter() {
        let val = if matches!(
            k.extract::<String>()?.as_str(),
            "user_defined_macros" | "user_defined_filters" | "_log"
        ) {
            v
        } else {
            copy.call1((v, &memo))?
        };
        dst.set_item(k, val)?;
    }
    Ok(result)
}
#[pyfunction(signature=(dag,task_ids,include_downstream=false,include_upstream=true,include_direct_upstream=false,depth=None))]
pub(super) fn partial_subset<'p>(
    dag: Obj<'p>,
    task_ids: Obj<'p>,
    include_downstream: bool,
    include_upstream: bool,
    include_direct_upstream: bool,
    depth: Option<i64>,
) -> PyResult<Obj<'p>> {
    let py = dag.py();
    let mut keep = HashSet::<String>::new();
    let string = task_ids.is_instance_of::<PyString>();
    let lookup = if string {
        task_ids
    } else {
        py.import("builtins")?.call_method1("set", (task_ids,))?
    };
    let kw = PyDict::new(py);
    kw.set_item("depth", depth)?;
    let mut matched = vec![];
    let tasks = dag.getattr("task_dict")?;
    for (id, t) in tasks.cast::<PyDict>()?.iter() {
        if if string {
            id.contains(&lookup)?
        } else {
            lookup.contains(&id)?
        } {
            keep.insert(id.extract()?);
            matched.push(t);
        }
    }
    let setups = |t: &Obj<'_>, keep: &mut HashSet<String>| -> PyResult<()> {
        if !t.getattr("is_setup")?.is_truthy()? && !t.getattr("is_teardown")?.is_truthy()? {
            for rel in t
                .call_method0("get_upstreams_only_setups_and_teardowns")?
                .try_iter()?
            {
                keep.insert(rel?.getattr("task_id")?.extract()?);
            }
        }
        Ok(())
    };
    for t in &matched {
        if include_downstream {
            let opts = kw.copy()?;
            opts.set_item("upstream", false)?;
            for child in t
                .call_method("get_flat_relatives", (), Some(&opts))?
                .try_iter()?
            {
                let child = child?;
                keep.insert(child.getattr("task_id")?.extract()?);
                setups(&child, &mut keep)?;
            }
        } else if t.getattr("is_setup")?.is_truthy()? {
            for child in t.getattr("downstream_list")?.try_iter()? {
                let child = child?;
                if child.getattr("is_teardown")?.is_truthy()? {
                    keep.insert(child.getattr("task_id")?.extract()?);
                }
            }
        }
        if include_upstream {
            for rel in t
                .call_method("get_upstreams_follow_setups", (), Some(&kw))?
                .try_iter()?
            {
                keep.insert(rel?.getattr("task_id")?.extract()?);
            }
        } else {
            setups(t, &mut keep)?;
        }
    }
    if include_direct_upstream {
        for id in keep.clone() {
            keep.extend(
                tasks
                    .get_item(id)?
                    .getattr("upstream_task_ids")?
                    .extract::<HashSet<String>>()?,
            );
        }
    }
    let result = attr(py, "copy", "deepcopy")?.call1((&dag,))?;
    let selected = result.getattr("task_dict")?;
    for id in selected.cast::<PyDict>()?.keys().extract::<Vec<String>>()? {
        if !keep.contains(&id) {
            selected.del_item(id)?;
        }
    }
    fn prune(group: &Obj<'_>, selected: &Obj<'_>, dag: &Obj<'_>) -> PyResult<()> {
        let children = group.getattr("children")?;
        let proxy = attr(group.py(), "weakref", "proxy")?.call1((group,))?;
        for id in children.cast::<PyDict>()?.keys().iter() {
            let child = children.get_item(&id)?;
            if child.hasattr("children")? {
                child.setattr("parent_group", &proxy)?;
                prune(&child, selected, dag)?;
                if !child.getattr("children")?.is_empty()? {
                    continue;
                }
            } else if selected.contains(&id)? {
                let t = selected.get_item(&id)?;
                t.setattr("task_group", &proxy)?;
                t.setattr("_dag", dag)?;
                children.set_item(&id, t)?;
                continue;
            }
            children.del_item(&id)?;
            group
                .getattr("used_group_ids")?
                .call_method1("discard", (id,))?;
        }
        Ok(())
    }
    let root = result.getattr("task_group")?;
    prune(&root, &selected, &result)?;
    let groups = root.call_method0("get_task_group_dict")?;
    for (nodes, group) in [(&groups, true), (&selected, false)] {
        for node in nodes.call_method0("values")?.try_iter()? {
            let node = node?;
            for dir in ["upstream", "downstream"] {
                node.getattr(format!("{dir}_task_ids"))?
                    .call_method1("intersection_update", (&selected,))?;
                if group {
                    node.getattr(format!("{dir}_group_ids"))?
                        .call_method1("intersection_update", (&groups,))?;
                }
            }
        }
    }
    result.setattr("partial", selected.len()? < tasks.len()?)?;
    Ok(result)
}
