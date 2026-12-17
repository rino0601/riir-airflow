use super::*;
use std::collections::HashMap;

fn has_work_downstream(task: &Obj<'_>, ids: &HashSet<String>) -> PyResult<bool> {
    for next in task.getattr("downstream_list")?.try_iter()? {
        let next = next?;
        if ids.contains(&next.getattr("task_id")?.extract::<String>()?)
            && !next.getattr("is_teardown")?.is_truthy()?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

// A terminal teardown hands off to the last work tasks, skipping setup-only edges.
fn work_before<'p>(task: &Obj<'p>, ids: &HashSet<String>, out: &mut Vec<Obj<'p>>) -> PyResult<()> {
    for prev in task.getattr("upstream_list")?.try_iter()? {
        let prev = prev?;
        if !ids.contains(&prev.getattr("task_id")?.extract::<String>()?) {
            continue;
        }
        if prev.getattr("is_teardown")?.is_truthy()? {
            work_before(&prev, ids, out)?;
        } else if !prev.getattr("is_setup")?.is_truthy()? && !has_work_downstream(&prev, ids)? {
            out.push(prev);
        }
    }
    Ok(())
}

fn boundary<'p>(group: &Obj<'p>, upstream: bool) -> PyResult<Vec<Obj<'p>>> {
    let tasks = group.try_iter()?.collect::<PyResult<Vec<_>>>()?;
    let ids = tasks
        .iter()
        .map(|t| t.getattr("task_id")?.extract::<String>())
        .collect::<PyResult<HashSet<_>>>()?;
    let local = PySet::new(group.py(), &ids)?;
    let edges = if upstream {
        "upstream_task_ids"
    } else {
        "downstream_task_ids"
    };
    let mut result = vec![];
    for task in tasks {
        if !task
            .getattr(edges)?
            .call_method1("isdisjoint", (&local,))?
            .is_truthy()?
        {
            continue;
        }
        if !upstream && task.getattr("is_teardown")?.is_truthy()? {
            work_before(&task, &ids, &mut result)?;
        } else {
            result.push(task);
        }
    }
    Ok(result)
}

#[pyfunction]
pub(super) fn get_roots(s: Obj<'_>) -> PyResult<Obj<'_>> {
    iterator(s.py(), boundary(&s, true)?)
}

#[pyfunction]
pub(super) fn get_leaves(s: Obj<'_>) -> PyResult<Obj<'_>> {
    iterator(s.py(), boundary(&s, false)?)
}

#[pyfunction]
pub(super) fn roots(s: Obj<'_>) -> PyResult<Obj<'_>> {
    s.py()
        .get_type::<PyList>()
        .call1((s.call_method0("get_roots")?,))
}

#[pyfunction]
pub(super) fn leaves(s: Obj<'_>) -> PyResult<Obj<'_>> {
    s.py()
        .get_type::<PyList>()
        .call1((s.call_method0("get_leaves")?,))
}

#[pyfunction(signature=(s,other,upstream=true,edge_modifier=None))]
pub(super) fn update_relative<'p>(
    s: Obj<'p>,
    other: Obj<'p>,
    upstream: bool,
    edge_modifier: Option<Obj<'p>>,
) -> PyResult<()> {
    let py = s.py();
    let label = |source: Obj<'p>, target: Obj<'p>| -> PyResult<()> {
        if let Some(m) = &edge_modifier
            && m.is_truthy()?
        {
            m.call_method1("add_edge_info", (s.getattr("dag")?, source, target))?;
        }
        Ok(())
    };
    if is_group(&other)? {
        let (source, target) = if upstream { (&other, &s) } else { (&s, &other) };
        label(
            source.getattr("downstream_join_id")?,
            target.getattr("upstream_join_id")?,
        )?;
        target
            .getattr("upstream_group_ids")?
            .call_method1("add", (source.getattr("group_id")?,))?;
        source
            .getattr("downstream_group_ids")?
            .call_method1("add", (target.getattr("group_id")?,))?;
    } else {
        let node = py.import(NODE)?.getattr("DAGNode")?;
        for task in other.getattr("roots")?.try_iter()? {
            let task = task?;
            if !task.is_instance(&node)? {
                return Err(PyRuntimeError::new_err(format!(
                    "Relationships can only be set between TaskGroup or operators; received {}",
                    task.get_type().name()?
                )));
            }
            if s.eq(&task)? {
                continue;
            }
            let id = task.getattr("node_id")?;
            if upstream {
                s.getattr("upstream_task_ids")?
                    .call_method1("add", (&id,))?;
                label(id, s.getattr("upstream_join_id")?)?;
            } else {
                s.getattr("downstream_task_ids")?
                    .call_method1("add", (&id,))?;
                label(s.getattr("downstream_join_id")?, id)?;
            }
        }
    }
    Ok(())
}

fn outgoing(mut group: Obj<'_>) -> PyResult<Vec<Obj<'_>>> {
    while !group.is_none() {
        let tasks = group
            .call_method0("get_leaves")?
            .try_iter()?
            .collect::<PyResult<Vec<_>>>()?;
        if !tasks.is_empty() {
            return Ok(tasks);
        }
        let ids = group.getattr("upstream_task_ids")?;
        if ids.is_truthy()? {
            let dag = group.getattr("dag")?;
            return ids
                .try_iter()?
                .map(|id| dag.call_method1("get_task", (id?,)))
                .collect();
        }
        group = group.getattr("parent_group")?;
    }
    Ok(vec![])
}

#[pyfunction(signature=(s,task_or_task_list,upstream=false,edge_modifier=None))]
pub(super) fn set_relatives<'p>(
    s: Obj<'p>,
    task_or_task_list: Obj<'p>,
    upstream: bool,
    edge_modifier: Option<Obj<'p>>,
) -> PyResult<()> {
    let py = s.py();
    let others =
        if task_or_task_list.is_instance(&py.import("collections.abc")?.getattr("Sequence")?)? {
            task_or_task_list
        } else {
            PyList::new(py, [task_or_task_list])?.into_any()
        };
    // Capture empty-group passthrough before changing the group edge sets.
    let tasks = if upstream {
        s.call_method0("get_roots")?
            .try_iter()?
            .collect::<PyResult<Vec<_>>>()?
    } else {
        outgoing(s.clone())?
    };
    for other in others.try_iter()? {
        s.call_method1("update_relative", (other?, upstream, &edge_modifier))?;
    }
    let method = if upstream {
        "set_upstream"
    } else {
        "set_downstream"
    };
    for task in tasks {
        task.call_method1(method, (&others,))?;
    }
    Ok(())
}

#[pyfunction]
pub(super) fn alphabetical(s: Obj<'_>) -> PyResult<Vec<Obj<'_>>> {
    let mut items = vec![];
    for child in children(&s)?.try_iter()? {
        let child = child?;
        items.push((
            (
                !is_group(&child)?,
                child.getattr("node_id")?.extract::<String>()?,
            ),
            child,
        ));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(items.into_iter().map(|(_, child)| child).collect())
}

// Project edges from nested tasks onto the current group's direct children.
// Cycle validation includes non-root edges that don't constrain display order.
fn projection(
    nodes: &[Obj<'_>],
    dag: &Obj<'_>,
    groups: &Obj<'_>,
    all_edges: bool,
) -> PyResult<Vec<Vec<usize>>> {
    let mut indices = HashMap::new();
    for (i, node) in nodes.iter().enumerate() {
        indices.insert(node.getattr("node_id")?.extract::<String>()?, i);
    }
    let mut result = vec![];
    for (i, node) in nodes.iter().enumerate() {
        let ids = if all_edges && is_group(node)? {
            // Traversing mapped roots would enforce trigger rules during cycle checks.
            let mut ids = node
                .getattr("upstream_task_ids")?
                .extract::<HashSet<String>>()?;
            ids.extend(
                node.getattr("upstream_group_ids")?
                    .extract::<HashSet<Option<String>>>()?
                    .into_iter()
                    .flatten(),
            );
            for task in node.call_method0("iter_tasks")?.try_iter()? {
                ids.extend(
                    task?
                        .getattr("upstream_task_ids")?
                        .extract::<HashSet<String>>()?,
                );
            }
            ids
        } else {
            node.getattr("_topological_upstream_ids")?
                .extract::<HashSet<String>>()?
        };
        let mut deps = HashSet::new();
        for id in ids {
            if let Some(j) = indices.get(&id) {
                deps.insert(*j);
                continue;
            }
            let mut group = groups.call_method1("get", (&id,))?;
            if group.is_none() {
                group = dag.call_method1("get_task", (id,))?.getattr("task_group")?;
            }
            while !group.is_none() {
                if let Some(key) = group.getattr("node_id")?.extract::<Option<String>>()?
                    && let Some(j) = indices.get(&key)
                {
                    deps.insert(*j);
                    break;
                }
                group = group.getattr("parent_group")?;
            }
        }
        deps.remove(&i);
        result.push(deps.into_iter().collect());
    }
    Ok(result)
}

#[pyfunction(signature=(s,*,group_dict=None))]
pub(super) fn topological<'p>(s: Obj<'p>, group_dict: Option<Obj<'p>>) -> PyResult<Obj<'p>> {
    let nodes = children(&s)?.try_iter()?.collect::<PyResult<Vec<_>>>()?;
    let dag = s.getattr("dag")?;
    let groups = match group_dict {
        Some(g) => g,
        None => dag
            .getattr("task_group")?
            .call_method0("get_task_group_dict")?,
    };
    let deps = projection(&nodes, &dag, &groups, false)?;
    let order = s
        .call_method1("_compute_pass_order", (&deps,))?
        .extract::<Vec<usize>>()?;
    if order.len() != nodes.len() {
        return s.call_method1("_sort_cyclic_projection", (nodes, deps));
    }
    Ok(PyList::new(s.py(), order.into_iter().map(|i| &nodes[i]))?.into_any())
}

#[pyfunction(signature=(s,*,group_dict))]
pub(super) fn cycles(s: Obj<'_>, group_dict: Obj<'_>) -> PyResult<Vec<Vec<String>>> {
    let nodes = children(&s)?.try_iter()?.collect::<PyResult<Vec<_>>>()?;
    let deps = projection(&nodes, &s.getattr("dag")?, &group_dict, true)?;
    let components = s
        .call_method1("_find_projection_components", (deps,))?
        .extract::<Vec<usize>>()?;
    let mut indices = HashMap::new();
    let mut members: Vec<Vec<String>> = vec![];
    for (node, c) in nodes.iter().zip(components) {
        let i = indices.entry(c).or_insert_with(|| {
            members.push(vec![]);
            members.len() - 1
        });
        members[*i].push(node.getattr("node_id")?.extract()?);
    }
    members.retain(|m| m.len() > 1);
    Ok(members)
}
