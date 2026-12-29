use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyModule, PySet, PyString, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.edges";

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let dependency_mixin = py
        .import("airflow.sdk.definitions.param")?
        .getattr("DependencyMixin")?;
    module.add("DependencyMixin", &dependency_mixin)?;
    let builtins = py.import("builtins")?;
    let partialmethod = py.import("functools")?.getattr("partialmethod")?;
    let property = builtins.getattr("property")?;

    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item(
        "__doc__",
        "Add metadata to edges between tasks or task groups.",
    )?;
    for (name, function) in [
        ("__init__", wrap_pyfunction!(init, module)?),
        ("set_upstream", wrap_pyfunction!(set_upstream, module)?),
        ("set_downstream", wrap_pyfunction!(set_downstream, module)?),
        (
            "update_relative",
            wrap_pyfunction!(update_relative, module)?,
        ),
        ("add_edge_info", wrap_pyfunction!(add_edge_info, module)?),
    ] {
        namespace.set_item(name, partialmethod.call1((function,))?)?;
    }
    namespace.set_item(
        "roots",
        property.call1((wrap_pyfunction!(roots, module)?,))?,
    )?;
    namespace.set_item(
        "leaves",
        property.call1((wrap_pyfunction!(leaves, module)?,))?,
    )?;
    module.add(
        "EdgeModifier",
        py.get_type::<PyType>().call1((
            "EdgeModifier",
            PyTuple::new(py, [dependency_mixin])?,
            namespace,
        ))?,
    )?;
    module.add_function(wrap_pyfunction!(label, module)?)?;

    let typing = py.import("typing")?;
    let fields = PyDict::new(py);
    fields.set_item(
        "label",
        py.get_type::<PyString>()
            .call_method1("__or__", (py.None(),))?,
    )?;
    let edge_info = typing
        .getattr("TypedDict")?
        .call1(("EdgeInfoType", fields))?;
    edge_info.setattr("__module__", MODULE_PATH)?;
    edge_info.setattr(
        "__doc__",
        "Extra metadata stored by a DAG for a single edge.",
    )?;
    module.add("EdgeInfoType", edge_info)?;
    Ok(())
}

#[pyfunction(signature = (slf, label=None))]
fn init(slf: &Bound<'_, PyAny>, label: Option<&Bound<'_, PyAny>>) -> PyResult<()> {
    let py = slf.py();
    match label {
        Some(label) => slf.setattr("label", label)?,
        None => slf.setattr("label", py.None())?,
    }
    slf.setattr("_upstream", PyList::empty(py))?;
    slf.setattr("_downstream", PyList::empty(py))
}

/// Create an EdgeModifier that sets a human-readable label on the edge.
#[pyfunction(name = "Label")]
#[pyo3(pass_module)]
fn label(module: &Bound<'_, PyModule>, label: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    Ok(module.getattr("EdgeModifier")?.call1((label,))?.unbind())
}

#[pyfunction]
fn roots(slf: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    Ok(slf.getattr("_downstream")?.unbind())
}

#[pyfunction]
fn leaves(slf: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    Ok(slf.getattr("_upstream")?.unbind())
}

#[derive(Clone, Copy)]
enum Direction {
    Upstream,
    Downstream,
}

impl Direction {
    fn stream(self) -> &'static str {
        match self {
            Self::Upstream => "_upstream",
            Self::Downstream => "_downstream",
        }
    }

    fn opposite(self) -> Self {
        match self {
            Self::Upstream => Self::Downstream,
            Self::Downstream => Self::Upstream,
        }
    }

    fn setter(self) -> &'static str {
        match self {
            Self::Upstream => "set_upstream",
            Self::Downstream => "set_downstream",
        }
    }
}

fn task_group<'py>(
    node: &Bound<'py, PyAny>,
    dag_node: &Bound<'py, PyAny>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    if node.is_instance(dag_node)? {
        let group = node.getattr("task_group")?;
        if group.is_truthy()? {
            return Ok(Some(group));
        }
    }
    Ok(None)
}

fn convert_stream(
    modifier: &Bound<'_, PyAny>,
    direction: Direction,
    dag_node: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let stream = PyList::empty(modifier.py());
    for node in modifier.getattr(direction.stream())?.try_iter()? {
        let node = node?;
        if let Some(group) = task_group(&node, dag_node)?
            && !group.getattr("is_root")?.is_truthy()?
        {
            stream.append(group)?;
        } else {
            stream.append(node)?;
        }
    }
    modifier.setattr(direction.stream(), stream)
}

fn connect(
    modifier: &Bound<'_, PyAny>,
    other: &Bound<'_, PyAny>,
    direction: Direction,
) -> PyResult<()> {
    let py = modifier.py();
    // BaseOperator imports EdgeModifier. Resolve node types only when a DAG
    // declares a relationship, after the SDK has finished loading its classes.
    let operator = py
        .import("airflow.sdk.definitions._internal.abstractoperator")?
        .getattr("AbstractOperator")?;
    let group_type = py
        .import("airflow.sdk.definitions.taskgroup")?
        .getattr("TaskGroup")?;
    let xcom_arg = py
        .import("airflow.sdk.definitions.xcom_arg")?
        .getattr("XComArg")?;
    let dag_node = PyTuple::new(py, [&operator, &group_type])?;
    let allowed = PyTuple::new(py, [&xcom_arg, dag_node.as_any()])?;

    let sequence = py.import("collections.abc")?.getattr("Sequence")?;
    let nodes = if other.is_instance(&sequence)? {
        other.clone()
    } else {
        PyTuple::new(py, [other])?.into_any()
    };
    let stream = modifier.getattr(direction.stream())?;
    for node in nodes.try_iter()? {
        let node = node?;
        if !node.is_instance(allowed.as_any())? {
            let name = node.get_type().getattr("__name__")?;
            return Err(PyTypeError::new_err(format!(
                "Cannot use edge labels with {name}, only tasks, XComArg or TaskGroups"
            )));
        }
        stream.call_method1("append", (node,))?;
    }

    let opposite = direction.opposite();
    let other_stream = modifier.getattr(opposite.stream())?;
    if stream.is_truthy()? && other_stream.is_truthy()? {
        let groups = PySet::empty(py)?;
        for node in modifier
            .getattr("_upstream")?
            .try_iter()?
            .chain(modifier.getattr("_downstream")?.try_iter()?)
        {
            let node = node?;
            let mut group = task_group(&node, &dag_node)?;
            if group.is_none() {
                // TaskGroup is also a DAGNode. Its parent takes precedence.
                if node.is_instance(&group_type)? {
                    groups.add(node.getattr("group_id")?)?;
                    continue;
                }
                if node.is_instance(&xcom_arg)? {
                    group = task_group(&node.getattr("operator")?, &dag_node)?;
                }
            }
            if let Some(group) = group {
                if group.getattr("is_root")?.is_truthy()? {
                    groups.add("root")?;
                } else {
                    groups.add(group.getattr("group_id")?)?;
                }
            }
        }
        if groups.len() != 1 {
            convert_stream(modifier, Direction::Upstream, &dag_node)?;
            convert_stream(modifier, Direction::Downstream, &dag_node)?;
        }
    }

    let kwargs = PyDict::new(py);
    kwargs.set_item("edge_modifier", modifier)?;
    for node in modifier.getattr(opposite.stream())?.try_iter()? {
        node?.call_method(direction.setter(), (other,), Some(&kwargs))?;
    }
    Ok(())
}

#[pyfunction(signature = (slf, other, edge_modifier=None))]
fn set_upstream(
    slf: &Bound<'_, PyAny>,
    other: &Bound<'_, PyAny>,
    edge_modifier: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let _ = edge_modifier;
    connect(slf, other, Direction::Upstream)
}

#[pyfunction(signature = (slf, other, edge_modifier=None))]
fn set_downstream(
    slf: &Bound<'_, PyAny>,
    other: &Bound<'_, PyAny>,
    edge_modifier: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let _ = edge_modifier;
    connect(slf, other, Direction::Downstream)
}

#[pyfunction(signature = (slf, other, upstream=true, edge_modifier=None))]
fn update_relative(
    slf: &Bound<'_, PyAny>,
    other: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = Bound::is_truthy)] upstream: bool,
    edge_modifier: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let _ = edge_modifier;
    let direction = if upstream {
        Direction::Upstream
    } else {
        Direction::Downstream
    };
    slf.call_method1(direction.setter(), (other,))?;
    Ok(())
}

#[pyfunction]
fn add_edge_info(
    slf: &Bound<'_, PyAny>,
    dag: &Bound<'_, PyAny>,
    upstream_id: &Bound<'_, PyAny>,
    downstream_id: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let info = PyDict::new(slf.py());
    info.set_item("label", slf.getattr("label")?)?;
    dag.call_method1("set_edge_info", (upstream_id, downstream_id, info))?;
    Ok(())
}
