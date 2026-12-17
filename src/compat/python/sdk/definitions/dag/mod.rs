use pyo3::{
    exceptions::{PyAttributeError, PyTypeError, PyValueError},
    prelude::*,
    types::{PyDict, PyFrozenSet, PyList, PySet, PyString, PyTuple},
};
mod config;
mod factory;
mod graph;
use config::*;
use factory::*;
use graph::*;

type Obj<'p> = Bound<'p, PyAny>;
pub const MODULE_PATH: &str = "airflow.sdk.definitions.dag";
const CONTEXT: &str = "airflow.sdk.definitions._internal.contextmanager";
const PARAM: &str = "airflow.sdk.definitions.param";
const LOOP: &str = "airflow.sdk.definitions._internal.loop";
fn attr<'p>(py: Python<'p>, module: &str, name: &str) -> PyResult<Obj<'p>> {
    py.import(module)?.getattr(name)
}
fn exception(py: Python<'_>, name: &str, msg: String) -> PyResult<PyErr> {
    Ok(PyErr::from_value(
        attr(py, "airflow.sdk.exceptions", name)?.call1((msg,))?,
    ))
}
pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
    m.add_function(wrap_pyfunction!(dag, &m)?)?;
    m.add_function(wrap_pyfunction!(_create_timetable, &m)?)?;
    m.add_function(wrap_pyfunction!(_run_task, &m)?)?;
    m.add("__all__", vec!["DAG", "dag"])?;
    m.add("TAG_MAX_LEN", 100)?;
    Ok(m)
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let ns = PyDict::new(py);
    let method = attr(py, "functools", "partialmethod")?;
    let prop = attr(py, "builtins", "property")?;
    macro_rules! methods {
        ($($name:ident),*) => {
            $(ns.set_item(stringify!($name), method.call1((wrap_pyfunction!($name, m)?,))?)?;)*
        }
    }
    macro_rules! properties {
        ($($name:ident),*) => {
            $(ns.set_item(stringify!($name), prop.call1((wrap_pyfunction!($name, m)?,))?)?;)*
        }
    }
    methods!(
        __attrs_post_init__,
        __enter__,
        __exit__,
        __eq__,
        __lt__,
        __hash__,
        __repr__,
        __rich_repr__,
        __deepcopy__,
        __getitem__,
        validate,
        validate_setup_teardown,
        param,
        resolve_template_files,
        get_template_env,
        set_dependency,
        topological_sort,
        partial_subset,
        has_task,
        has_task_group,
        get_task,
        add_task,
        add_tasks,
        _remove_task,
        add_result,
        check_cycle,
        cli,
        get_edge_info,
        set_edge_info,
        test
    );
    properties!(
        task_ids,
        teardowns,
        tasks_upstream_of_teardowns,
        folder,
        owner,
        roots,
        leaves,
        task_group_dict,
        task
    );
    ns.set_item(
        "tasks",
        prop.call1((wrap_pyfunction!(tasks, m)?, wrap_pyfunction!(set_tasks, m)?))?,
    )?;
    let fields = fields(m)?;
    let excluded = [
        "last_loaded",
        "user_defined_filters",
        "user_defined_macros",
        "partial",
        "params",
        "task_dict",
        "template_searchpath",
        "sla_miss_callback",
        "on_success_callback",
        "on_failure_callback",
        "template_undefined",
        "jinja_environment_kwargs",
        "has_on_success_callback",
        "has_on_failure_callback",
        "auto_register",
        "schedule",
    ];
    let names = fields.keys().extract::<Vec<String>>()?;
    ns.set_item(
        "_DAG__serialized_fields",
        PyFrozenSet::new(py, names.iter().filter(|n| !excluded.contains(&n.as_str())))?,
    )?;
    ns.set_item(
        "get_serialized_fields",
        py.import("builtins")?.call_method1(
            "classmethod",
            (wrap_pyfunction!(get_serialized_fields, m)?,),
        )?,
    )?;
    let kw = PyDict::new(py);
    kw.set_item("class_body", ns)?;
    for name in ["slots", "repr", "eq", "order"] {
        kw.set_item(name, false)?;
    }
    let setters = py.import("attrs.setters")?;
    kw.set_item(
        "on_setattr",
        setters.call_method1(
            "pipe",
            (setters.getattr("convert")?, setters.getattr("validate")?),
        )?,
    )?;
    let cls = py
        .import("attrs")?
        .call_method("make_class", ("DAG", fields), Some(&kw))?;
    cls.setattr("__module__", MODULE_PATH)?;
    m.add("DAG", cls)
}

#[pyfunction]
fn get_serialized_fields(cls: Obj<'_>) -> PyResult<Obj<'_>> {
    cls.getattr("_DAG__serialized_fields")
}
#[pyfunction]
fn __enter__(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    attr(dag.py(), CONTEXT, "DagContext")?.call_method1("push", (&dag,))?;
    Ok(dag)
}
#[pyfunction]
fn __exit__(dag: Obj<'_>, _ty: Obj<'_>, _err: Obj<'_>, _tb: Obj<'_>) -> PyResult<()> {
    attr(dag.py(), CONTEXT, "DagContext")?.call_method0("pop")?;
    Ok(())
}
#[pyfunction]
fn __repr__(dag: Obj<'_>) -> PyResult<String> {
    Ok(format!("<DAG: {}>", dag.getattr("dag_id")?))
}
#[pyfunction]
fn __rich_repr__(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = dag.py();
    Ok(PyList::new(
        py,
        [
            ("dag_id", dag.getattr("dag_id")?),
            ("schedule", dag.getattr("schedule")?),
            (
                "#tasks",
                dag.getattr("task_dict")?
                    .len()?
                    .into_pyobject(py)?
                    .into_any(),
            ),
        ],
    )?
    .into_any())
}
const HASH: [&str; 8] = [
    "dag_id",
    "task_ids",
    "start_date",
    "end_date",
    "fileloc",
    "template_searchpath",
    "last_loaded",
    "schedule",
];
#[pyfunction]
fn __eq__(dag: Obj<'_>, other: Obj<'_>) -> PyResult<bool> {
    if !dag.get_type().is(other.get_type()) {
        return Ok(false);
    }
    for key in HASH {
        if !dag.getattr(key)?.eq(other.getattr(key)?)? {
            return Ok(false);
        }
    }
    Ok(true)
}
#[pyfunction]
fn __lt__(dag: Obj<'_>, other: Obj<'_>) -> PyResult<bool> {
    dag.getattr("dag_id")?.lt(other.getattr("dag_id")?)
}
#[pyfunction]
fn __hash__(dag: Obj<'_>) -> PyResult<isize> {
    let mut values = vec![dag.get_type().into_any()];
    for key in HASH {
        let mut v = dag.getattr(key)?;
        if v.is_instance_of::<PyList>() {
            v = dag.py().import("builtins")?.call_method1("tuple", (v,))?
        }
        if v.hash().is_err() {
            v = v.repr()?.into_any()
        }
        values.push(v)
    }
    PyTuple::new(dag.py(), values)?.hash()
}
#[pyfunction]
fn cli(dag: Obj<'_>) -> PyResult<()> {
    dag.call_method0("check_cycle")?;
    let kw = PyDict::new(dag.py());
    kw.set_item("dag_parser", true)?;
    let args = dag
        .py()
        .import("airflow.cli.cli_parser")?
        .call_method("get_parser", (), Some(&kw))?
        .call_method0("parse_args")?;
    args.setattr("dag_id", dag.getattr("dag_id")?)?;
    args.call_method1("func", (&args, dag))?;
    Ok(())
}

#[pyfunction(signature=(dag,*args,**kwargs))]
fn test<'p>(
    dag: Obj<'p>,
    args: &Bound<'p, PyTuple>,
    kwargs: Option<&Bound<'p, PyDict>>,
) -> PyResult<Obj<'p>> {
    let py = dag.py();
    let mut all = vec![dag];
    all.extend(args.iter());
    attr(py, "riir_airflow._dag_test", "_run_test")?.call(PyTuple::new(py, all)?, kwargs)
}
#[pyfunction(signature=(**kwargs))]
fn _run_task<'p>(py: Python<'p>, kwargs: Option<&Bound<'p, PyDict>>) -> PyResult<Obj<'p>> {
    attr(py, "riir_airflow._dag_test", "_run_task")?.call((), kwargs)
}
