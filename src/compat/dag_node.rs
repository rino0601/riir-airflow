use crate::dag_graph::KeyKind;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

type Obj<'p> = Bound<'p, PyAny>;

pub(super) fn validate_key(value: &Obj<'_>, kind: KeyKind) -> PyResult<()> {
    let key = value.extract::<String>().map_err(|_| {
        PyTypeError::new_err(format!(
            "The key has to be a string and is {}:{value}",
            value.get_type()
        ))
    })?;
    kind.validate(&key).map_err(PyValueError::new_err)
}

pub(super) fn bind(m: &Bound<'_, PyModule>, ns: &Bound<'_, PyDict>) -> PyResult<()> {
    let py = m.py();
    let method = py.import("functools")?.getattr("partialmethod")?;
    let property = py.import("builtins")?.getattr("property")?;
    for (name, f) in [
        ("has_dag", wrap_pyfunction!(has_dag, m)?),
        ("get_dag", wrap_pyfunction!(get_dag, m)?),
        ("set_upstream", wrap_pyfunction!(set_upstream, m)?),
        ("set_downstream", wrap_pyfunction!(set_downstream, m)?),
        ("get_direct_relative_ids", wrap_pyfunction!(direct_ids, m)?),
        ("get_direct_relatives", wrap_pyfunction!(direct, m)?),
        ("get_flat_relative_ids", wrap_pyfunction!(flat_ids, m)?),
        ("get_flat_relatives", wrap_pyfunction!(flat, m)?),
        ("get_upstreams_follow_setups", wrap_pyfunction!(follow, m)?),
        ("get_upstreams_only_setups", wrap_pyfunction!(setups, m)?),
        (
            "get_upstreams_only_setups_and_teardowns",
            wrap_pyfunction!(scoped, m)?,
        ),
    ] {
        ns.set_item(name, method.call1((f,))?)?;
    }
    for (name, f) in [
        ("dag_id", wrap_pyfunction!(dag_id, m)?),
        ("log", wrap_pyfunction!(log, m)?),
        ("upstream_list", wrap_pyfunction!(upstream_list, m)?),
        ("downstream_list", wrap_pyfunction!(downstream_list, m)?),
    ] {
        ns.set_item(name, property.call1((f,))?)?;
    }
    Ok(())
}

#[pyfunction]
fn log(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = s.py();
    let getattr = py.import("builtins")?.getattr("getattr")?;
    let configured = getattr.call1((&s, "_logger_name", py.None()))?;
    let prefix = getattr.call1((&s, "_log_config_logger_name", py.None()))?;
    let mut name = if configured.is_none() {
        s.get_type().fully_qualified_name()?.extract::<String>()?
    } else {
        configured.extract::<String>()?
    };
    if prefix.is_truthy()? {
        name = if name.is_empty() {
            prefix.extract()?
        } else {
            format!("{prefix}.{name}")
        };
    }
    py.import("logging")?.call_method1("getLogger", (name,))
}

#[pyfunction]
fn get_dag(s: Obj<'_>) -> PyResult<Obj<'_>> {
    s.getattr("dag")
}
#[pyfunction]
fn has_dag(s: Obj<'_>) -> PyResult<bool> {
    Ok(!get_dag(s)?.is_none())
}
#[pyfunction]
fn dag_id(s: Obj<'_>) -> PyResult<Obj<'_>> {
    get_dag(s)?.getattr("dag_id")
}

#[pyfunction]
fn shift<'p>(s: Obj<'p>, upstream: bool, reverse: bool, other: Obj<'p>) -> PyResult<Obj<'p>> {
    s.call_method1(
        if upstream {
            "set_upstream"
        } else {
            "set_downstream"
        },
        (&other,),
    )?;
    Ok(if reverse { s } else { other })
}
#[pyfunction(signature=(s,task_or_task_list,edge_modifier=None))]
fn set_upstream(
    s: Obj<'_>,
    task_or_task_list: Obj<'_>,
    edge_modifier: Option<Obj<'_>>,
) -> PyResult<()> {
    s.call_method1("_set_relatives", (task_or_task_list, true, edge_modifier))?;
    Ok(())
}
#[pyfunction(signature=(s,task_or_task_list,edge_modifier=None))]
fn set_downstream(
    s: Obj<'_>,
    task_or_task_list: Obj<'_>,
    edge_modifier: Option<Obj<'_>>,
) -> PyResult<()> {
    s.call_method1("_set_relatives", (task_or_task_list, false, edge_modifier))?;
    Ok(())
}
#[pyfunction(signature=(s,upstream=false))]
fn direct_ids(s: Obj<'_>, upstream: bool) -> PyResult<Obj<'_>> {
    s.getattr(if upstream {
        "upstream_task_ids"
    } else {
        "downstream_task_ids"
    })
}
#[pyfunction(signature=(s,upstream=false))]
fn direct(s: Obj<'_>, upstream: bool) -> PyResult<Obj<'_>> {
    let dag = s.getattr("dag")?;
    let tasks = PyList::empty(s.py());
    for id in direct_ids(s, upstream)?.try_iter()? {
        tasks.append(dag.call_method1("get_task", (id?,))?)?;
    }
    Ok(tasks.into_any())
}
#[pyfunction]
fn upstream_list(s: Obj<'_>) -> PyResult<Obj<'_>> {
    direct(s, true)
}
#[pyfunction]
fn downstream_list(s: Obj<'_>) -> PyResult<Obj<'_>> {
    direct(s, false)
}

#[pyfunction(signature=(s,*,upstream=false,depth=None))]
fn flat_ids(
    s: Obj<'_>,
    upstream: bool,
    depth: Option<i64>,
) -> PyResult<std::collections::HashSet<String>> {
    let depth = depth
        .map(|d| {
            usize::try_from(d)
                .map_err(|_| PyValueError::new_err(format!("depth must be non-negative, got {d}")))
        })
        .transpose()?;
    let dag = s.call_method0("get_dag")?;
    if dag.is_none() {
        return Ok(Default::default());
    }
    crate::dag_graph::relative_ids(direct_ids(s, upstream)?.extract()?, depth, |id| {
        dag.getattr("task_dict")?
            .get_item(id)?
            .call_method1("get_direct_relative_ids", (upstream,))?
            .extract()
    })
}
#[pyfunction(signature=(s,upstream=false,depth=None))]
fn flat(s: Obj<'_>, upstream: bool, depth: Option<i64>) -> PyResult<Vec<Obj<'_>>> {
    let dag = s.call_method0("get_dag")?;
    flat_ids(s, upstream, depth)?
        .into_iter()
        .map(|id| dag.getattr("task_dict")?.get_item(id))
        .collect()
}

fn scope(s: Obj<'_>, depth: Option<i64>, relevant: bool, only_setups: bool) -> PyResult<Obj<'_>> {
    let downstream = if relevant {
        Some(flat(s.clone(), false, None)?)
    } else {
        None
    };
    let tasks = crate::dag_graph::upstream_scope(
        flat(s.clone(), true, depth)?,
        downstream,
        only_setups,
        |task| task.getattr("is_setup")?.is_truthy(),
        |task| task.getattr("is_teardown")?.is_truthy(),
        |task| task.getattr("downstream_list")?.extract(),
        |task| task.getattr("task_id")?.extract(),
    )?;
    Ok(PyList::new(s.py(), tasks)?.try_iter()?.into_any())
}
#[pyfunction(signature=(s,depth=None))]
fn follow(s: Obj<'_>, depth: Option<i64>) -> PyResult<Obj<'_>> {
    scope(s, depth, false, false)
}
#[pyfunction]
fn setups(s: Obj<'_>) -> PyResult<Obj<'_>> {
    scope(s, None, true, true)
}
#[pyfunction]
fn scoped(s: Obj<'_>) -> PyResult<Obj<'_>> {
    scope(s, None, true, false)
}

#[pyfunction(signature = (slf, other, upstream=true, edge_modifier=None))]
fn update_relative(
    slf: &Bound<'_, PyAny>,
    other: &Bound<'_, PyAny>,
    upstream: bool,
    edge_modifier: Option<&Bound<'_, PyAny>>,
) {
    let _ = (slf, other, upstream, edge_modifier);
}

pub(super) fn bind_dependency(m: &Bound<'_, PyModule>, ns: &Bound<'_, PyDict>) -> PyResult<()> {
    let method = m.py().import("functools")?.getattr("partialmethod")?;
    ns.set_item(
        "update_relative",
        method.call1((wrap_pyfunction!(update_relative, m)?,))?,
    )?;
    for (name, upstream, reverse) in [
        ("__rshift__", false, false),
        ("__lshift__", true, false),
        ("__rrshift__", true, true),
        ("__rlshift__", false, true),
    ] {
        ns.set_item(
            name,
            method.call1((wrap_pyfunction!(shift, m)?, upstream, reverse))?,
        )?;
    }
    Ok(())
}
