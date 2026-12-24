use super::timetables::interval::delta_type;
use pyo3::exceptions::{
    PyAttributeError, PyNotImplementedError, PyRuntimeError, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFrozenSet, PyList, PySet, PyString, PyTuple};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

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

#[pyfunction(signature=(**kwargs))]
fn _run_task<'p>(py: Python<'p>, kwargs: Option<&Bound<'p, PyDict>>) -> PyResult<Obj<'p>> {
    attr(py, "riir_airflow._dag_test", "_run_task")?.call((), kwargs)
}

fn fields<'p>(m: &Bound<'p, PyModule>) -> PyResult<Bound<'p, PyDict>> {
    let py = m.py();
    let attrs = py.import("attrs")?;
    let fields = PyDict::new(py);
    let builtins = py.import("builtins")?;
    let partial = attr(py, "functools", "partial")?;
    let config = attr(py, "airflow.sdk.configuration", "conf")?;
    // attrs preserves declaration order for dependent factories and validators.
    for name in [
        "dag_id",
        "description",
        "default_args",
        "start_date",
        "end_date",
        "timezone",
        "schedule",
        "timetable",
        "template_searchpath",
        "template_undefined",
        "user_defined_macros",
        "user_defined_filters",
        "max_active_tasks",
        "max_active_runs",
        "max_consecutive_failed_dag_runs",
        "dagrun_timeout",
        "deadline",
        "sla_miss_callback",
        "catchup",
        "on_success_callback",
        "on_failure_callback",
        "doc_md",
        "params",
        "access_control",
        "is_paused_upon_creation",
        "jinja_environment_kwargs",
        "render_template_as_native_obj",
        "tags",
        "owner_links",
        "auto_register",
        "fail_fast",
        "allowed_run_types",
        "dag_display_name",
        "task_dict",
        "task_group",
        "fileloc",
        "relative_fileloc",
        "bundle_name",
        "partial",
        "edge_info",
        "has_on_success_callback",
        "has_on_failure_callback",
        "disable_bundle_versioning",
        "rerun_with_latest_version",
        "last_loaded",
    ] {
        let kw = PyDict::new(py);
        kw.set_item("kw_only", name != "dag_id")?;
        if matches!(
            name,
            "timezone"
                | "timetable"
                | "task_dict"
                | "fileloc"
                | "relative_fileloc"
                | "bundle_name"
                | "partial"
                | "edge_info"
                | "has_on_success_callback"
                | "has_on_failure_callback"
                | "last_loaded"
        ) {
            kw.set_item("init", false)?;
        }
        if matches!(name, "task_group" | "schedule") {
            kw.set_item("on_setattr", attr(py, "attrs.setters", "frozen")?)?;
        }
        match name {
            "dag_id" => (),
            "default_args" | "task_dict" | "edge_info" | "owner_links" => {
                kw.set_item("factory", builtins.getattr("dict")?)?
            }
            "tags" => kw.set_item("factory", builtins.getattr("set")?)?,
            "auto_register" => kw.set_item("default", true)?,
            "render_template_as_native_obj" | "fail_fast" | "partial" => {
                kw.set_item("default", false)?
            }
            "template_undefined" => {
                kw.set_item("default", attr(py, "jinja2", "StrictUndefined")?)?
            }
            "max_active_tasks" | "max_active_runs" | "max_consecutive_failed_dag_runs" => {
                let f = partial.call1((
                    config.getattr("getint")?,
                    "core",
                    format!("{name}_per_dag"),
                ))?;
                kw.set_item("factory", &f)?;
                let opts = PyDict::new(py);
                opts.set_item("factory", f)?;
                kw.set_item(
                    "converter",
                    attr(py, "attrs.converters", "default_if_none")?.call((), Some(&opts))?,
                )?;
            }
            "catchup" | "disable_bundle_versioning" => {
                let (section, key) = if name == "catchup" {
                    ("scheduler", "catchup_by_default")
                } else {
                    ("dag_processor", name)
                };
                kw.set_item(
                    "factory",
                    partial.call1((config.getattr("getboolean")?, section, key))?,
                )?;
            }
            "timezone"
            | "timetable"
            | "dag_display_name"
            | "task_group"
            | "start_date"
            | "has_on_success_callback"
            | "has_on_failure_callback" => {
                let f = partial.call1((wrap_pyfunction!(default_value, m)?, name))?;
                kw.set_item("default", attrs.call_method1("Factory", (f, true))?)?;
            }
            "fileloc" => kw.set_item("factory", wrap_pyfunction!(fileloc, m)?)?,
            _ => kw.set_item("default", py.None())?,
        }
        match name {
            "default_args" => kw.set_item("converter", attr(py, "copy", "copy")?)?,
            "auto_register" | "fail_fast" | "render_template_as_native_obj" => {
                kw.set_item("converter", builtins.getattr("bool")?)?
            }
            "template_searchpath"
            | "tags"
            | "access_control"
            | "deadline"
            | "allowed_run_types"
            | "doc_md"
            | "rerun_with_latest_version" => kw.set_item(
                "converter",
                partial.call1((wrap_pyfunction!(convert, m)?, name))?,
            )?,
            "params" => {
                let opts = PyDict::new(py);
                opts.set_item("takes_self", true)?;
                kw.set_item(
                    "converter",
                    attrs.call_method("Converter", (wrap_pyfunction!(params, m)?,), Some(&opts))?,
                )?;
            }
            _ => (),
        }
        if matches!(
            name,
            "dag_id"
                | "description"
                | "default_args"
                | "max_active_tasks"
                | "max_active_runs"
                | "max_consecutive_failed_dag_runs"
                | "dagrun_timeout"
                | "deadline"
                | "sla_miss_callback"
                | "catchup"
                | "params"
                | "tags"
                | "owner_links"
                | "allowed_run_types"
                | "dag_display_name"
        ) {
            kw.set_item("validator", wrap_pyfunction!(validate_field, m)?)?;
        }
        fields.set_item(name, attrs.call_method("field", (), Some(&kw))?)?;
    }
    Ok(fields)
}

#[pyfunction]
fn fileloc(py: Python<'_>) -> PyResult<Obj<'_>> {
    py.import("sys")?
        .call_method1("_getframe", (1,))?
        .getattr("f_code")?
        .getattr("co_filename")
}

#[pyfunction]
fn default_value<'p>(name: &str, dag: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = dag.py();
    match name {
        "dag_display_name" => dag.getattr("dag_id"),
        "task_group" => {
            let kw = PyDict::new(py);
            kw.set_item("dag", dag)?;
            attr(py, "airflow.sdk.definitions.taskgroup", "TaskGroup")?.call_method(
                "create_root",
                (),
                Some(&kw),
            )
        }
        "timetable" => timetable(&dag),
        "has_on_success_callback" | "has_on_failure_callback" => {
            Ok((!dag.getattr(&name[4..])?.is_none())
                .into_pyobject(py)?
                .to_owned()
                .into_any())
        }
        _ => {
            let tz = attr(py, "airflow.sdk", "timezone")?;
            let mut date = dag
                .getattr("default_args")?
                .call_method1("get", ("start_date",))?;
            if name == "timezone" && !dag.getattr("start_date")?.is_none() {
                date = dag.getattr("start_date")?;
            }
            if !date.is_none() && !date.is_instance(&attr(py, "datetime", "datetime")?)? {
                date = tz.call_method1("parse", (date,))?;
                if name == "start_date" {
                    dag.getattr("default_args")?.set_item("start_date", &date)?;
                }
            }
            if name == "start_date" {
                return Ok(date);
            }
            let default = attr(py, "airflow.settings", "TIMEZONE")?;
            if date.is_none() {
                return Ok(default);
            }
            let kw = PyDict::new(py);
            let zone = date.getattr("tzinfo")?;
            kw.set_item("tz", if zone.is_none() { default } else { zone })?;
            py.import("pendulum")?
                .call_method("instance", (date,), Some(&kw))?
                .getattr("timezone")
        }
    }
}

#[pyfunction]
fn params<'p>(value: Obj<'p>, dag: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = dag.py();
    let values = if value.is_truthy()? {
        value
    } else {
        PyDict::new(py).into_any()
    };
    let defaults = dag.getattr("default_args")?;
    if defaults.contains("params")? {
        values.call_method1("update", (defaults.call_method1("pop", ("params",))?,))?;
    }
    attr(py, PARAM, "ParamsDict")?.call1((values,))
}

#[pyfunction]
fn convert<'p>(name: &str, v: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = v.py();
    if v.is_none() {
        return if name == "tags" {
            Ok(PySet::empty(py)?.into_any())
        } else {
            Ok(v)
        };
    }
    match name {
        "tags" => py.import("builtins")?.call_method1("set", (v,)),
        "template_searchpath" if v.is_instance_of::<PyString>() => {
            Ok(PyTuple::new(py, [v])?.into_any())
        }
        "access_control" => {
            let result = PyDict::new(py);
            for pair in v.call_method0("items")?.try_iter()? {
                let pair = pair?;
                let perms = pair.get_item(1)?;
                if perms.is_instance_of::<PySet>() || perms.is_instance_of::<PyList>() {
                    let record = PyDict::new(py);
                    record.set_item(
                        "DAGs",
                        py.import("builtins")?.call_method1("set", (perms,))?,
                    )?;
                    result.set_item(pair.get_item(0)?, record)?;
                } else {
                    result.set_item(pair.get_item(0)?, perms)?;
                }
            }
            Ok(result.into_any())
        }
        "deadline" => {
            if v.is_instance(&attr(
                py,
                "airflow.sdk.definitions.deadline",
                "DeadlineAlert",
            )?)? {
                Ok(PyList::new(py, [v])?.into_any())
            } else {
                py.import("builtins")?.call_method1("list", (v,))
            }
        }
        "allowed_run_types" => {
            let ty = crate::compat::datamodels::class(py, "DagRunType")?;
            let mut values = vec![];
            if v.is_instance(&attr(py, "enum", "Enum")?)? {
                values.push(ty.call1((v,))?)
            } else {
                for item in v.try_iter()? {
                    values.push(ty.call1((item?,))?);
                }
            }
            Ok(PyFrozenSet::new(py, values)?.into_any())
        }
        "doc_md" if v.call_method1("endswith", (".md",))?.is_truthy()? => {
            match attr(py, "pathlib", "Path")?
                .call1((&v,))?
                .call_method0("read_text")
            {
                Err(e) if e.is_instance_of::<pyo3::exceptions::PyFileNotFoundError>(py) => Ok(v),
                other => other,
            }
        }
        "rerun_with_latest_version" => py.import("builtins")?.call_method1("bool", (v,)),
        _ => Ok(v),
    }
}

fn timetable<'p>(dag: &Obj<'p>) -> PyResult<Obj<'p>> {
    let py = dag.py();
    let schedule = dag.getattr("schedule")?;
    if schedule.is_instance(&attr(py, "airflow.sdk.bases.timetable", "BaseTimetable")?)?
        || attr(py, "airflow.timetables.base", "Timetable")
            .is_ok_and(|ty| schedule.is_instance(&ty).unwrap_or(false))
    {
        return Ok(schedule);
    }
    let asset = attr(py, "airflow.sdk.definitions.asset", "BaseAsset")?;
    let assets = if schedule.is_instance(&asset)? {
        schedule
    } else if !schedule.is_instance_of::<PyString>()
        && schedule.is_instance(&attr(py, "collections.abc", "Collection")?)?
    {
        let mut items = vec![];
        for item in schedule.try_iter()? {
            let item = item?;
            if !item.is_instance(&asset)? {
                return Err(PyValueError::new_err(
                    "All elements in 'schedule' should be either assets, asset references, or asset aliases",
                ));
            }
            items.push(item);
        }
        attr(py, "airflow.sdk.definitions.asset", "AssetAll")?.call1(PyTuple::new(py, items)?)?
    } else {
        return _create_timetable(schedule, dag.getattr("timezone")?);
    };
    attr(
        py,
        "airflow.sdk.definitions.timetables.assets",
        "AssetTriggeredTimetable",
    )?
    .call1((assets,))
}

#[pyfunction]
fn _create_timetable<'p>(interval: Obj<'p>, timezone: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = interval.py();
    let simple = if interval.is_none() {
        Some("NullTimetable")
    } else if interval.eq("@once")? {
        Some("OnceTimetable")
    } else if interval.eq("@continuous")? {
        Some("ContinuousTimetable")
    } else {
        None
    };
    if let Some(name) = simple {
        return attr(py, "airflow.sdk.definitions.timetables.simple", name)?.call0();
    }
    let data = attr(py, "airflow.sdk.configuration", "conf")?
        .call_method1("getboolean", ("scheduler", "create_cron_data_intervals"))?
        .is_truthy()?;
    let module = if data {
        "airflow.sdk.definitions.timetables.interval"
    } else {
        "airflow.sdk.definitions.timetables.trigger"
    };
    if interval.is_instance_of::<PyString>() {
        let kw = PyDict::new(py);
        kw.set_item("timezone", timezone)?;
        attr(
            py,
            module,
            if data {
                "CronDataIntervalTimetable"
            } else {
                "CronTriggerTimetable"
            },
        )?
        .call((interval,), Some(&kw))
    } else if interval.is_instance(&delta_type(py)?)? {
        attr(
            py,
            module,
            if data {
                "DeltaDataIntervalTimetable"
            } else {
                "DeltaTriggerTimetable"
            },
        )?
        .call1((interval,))
    } else {
        Err(PyValueError::new_err(format!(
            "{} is not a valid schedule.",
            interval.repr()?
        )))
    }
}
#[pyfunction]
fn validate_field(dag: Obj<'_>, field: Obj<'_>, v: Obj<'_>) -> PyResult<()> {
    let py = dag.py();
    let name = field.getattr("name")?.extract::<String>()?;
    let tt = dag.getattr("timetable")?;
    let require = |value: &Obj<'_>, ty: Obj<'_>| -> PyResult<()> {
        if !value.is_instance(&ty)? {
            return Err(PyTypeError::new_err(format!(
                "'{name}' must be {ty} (got {})",
                value.repr()?
            )));
        }
        Ok(())
    };
    match name.as_str() {
        "dag_id" => {
            attr(py, "airflow.sdk.definitions._internal.node", "validate_key")?.call1((v,))?;
        }
        "description" if !v.is_none() => require(&v, attr(py, "builtins", "str")?)?,
        "dag_display_name" => require(&v, attr(py, "builtins", "str")?)?,
        "default_args" => require(&v, attr(py, "builtins", "dict")?)?,
        "dagrun_timeout" if !v.is_none() => require(&v, attr(py, "datetime", "timedelta")?)?,
        "max_active_tasks" | "max_active_runs" | "max_consecutive_failed_dag_runs" => {
            require(&v, attr(py, "builtins", "int")?)?;
            if name == "max_active_runs" {
                let limit = tt.getattr("active_runs_limit")?;
                if !limit.is_none() && limit.lt(&v)? {
                    return Err(PyValueError::new_err(format!(
                        "Invalid max_active_runs: {} requires max_active_runs <= {limit}",
                        tt.get_type().name()?
                    )));
                }
            }
        }
        "tags" => {
            for t in v.try_iter()? {
                if t?.len()? > 100 {
                    return Err(PyValueError::new_err(
                        "tag cannot be longer than 100 characters",
                    ));
                }
            }
        }
        "deadline" if !v.is_none() => {
            for item in v.try_iter()? {
                require(
                    &item?,
                    attr(py, "airflow.sdk.definitions.deadline", "DeadlineAlert")?,
                )?;
            }
        }
        "sla_miss_callback" if !v.is_none() => {
            py.import("warnings")?.call_method1("warn",("The SLA feature is removed in Airflow 3.0, and replaced with a Deadline Alerts in >=3.1",))?;
        }
        "params" if tt.getattr("can_be_scheduled")?.is_truthy()? => {
            if let Err(e) = v.call_method0("validate") {
                if !e.is_instance(
                    py,
                    &attr(py, "airflow.sdk.exceptions", "ParamValidationError")?,
                ) {
                    return Err(e);
                }
                let error = PyValueError::new_err(format!(
                    "Dag {} is not allowed to define a Schedule, as there are required params without default values, or the default values are not valid.",
                    dag.getattr("dag_id")?.repr()?
                ));
                error.set_cause(py, Some(e));
                return Err(error);
            }
        }
        "catchup"
            if v.is_truthy()?
                && tt.getattr("can_be_scheduled")?.is_truthy()?
                && !dag.getattr("default_args")?.contains("start_date")?
                && dag.getattr("start_date")?.is_none() =>
        {
            return Err(PyValueError::new_err(
                "start_date is required when catchup=True",
            ));
        }
        "allowed_run_types" if v.is_truthy()? => {
            let (kind, reason) = if tt.getattr("asset_triggered")?.is_truthy()? {
                ("ASSET_TRIGGERED", "is scheduled by assets")
            } else if tt.getattr("can_be_scheduled")?.is_truthy()? {
                ("SCHEDULED", "has a schedule defined")
            } else {
                ("MANUAL", "has no schedule defined (schedule=None)")
            };
            if !v.contains(crate::compat::datamodels::class(py, "DagRunType")?.getattr(kind)?)? {
                return Err(PyValueError::new_err(format!(
                    "allowed_run_types must include {kind} when the Dag {reason}"
                )));
            }
        }
        "owner_links" => owner_links(&v)?,
        _ => (),
    }
    Ok(())
}
fn owner_links(links: &Obj<'_>) -> PyResult<()> {
    let py = links.py();
    let wrong = PyDict::new(py);
    for pair in links.call_method0("items")?.try_iter()? {
        let pair = pair?;
        let link = pair.get_item(1)?;
        let url = attr(py, "urllib.parse", "urlsplit")?.call1((&link,))?;
        let scheme = url.getattr("scheme")?;
        if scheme.eq("mailto")? {
            if !url.getattr("path")?.is_truthy()? {
                wrong.set_item("", link)?;
            }
        } else if !scheme.is_truthy()? || !url.getattr("netloc")?.is_truthy()? {
            wrong.set_item(pair.get_item(0)?, link)?;
        }
    }
    if !wrong.is_empty() {
        return Err(PyValueError::new_err(format!(
            "Wrong link format was used for the owner. Use a valid link \nBad formatted links are: {wrong}"
        )));
    }
    Ok(())
}
#[pyfunction]
fn __attrs_post_init__(dag: Obj<'_>) -> PyResult<()> {
    let py = dag.py();
    let tz = attr(py, "airflow.sdk", "timezone")?;
    let defaults = dag.getattr("default_args")?;
    for name in ["start_date", "end_date"] {
        if defaults.contains(name)? {
            let mut date = defaults.get_item(name)?;
            if date.is_instance_of::<PyString>() {
                let kw = PyDict::new(py);
                kw.set_item("timezone", dag.getattr("timezone")?)?;
                date = tz.call_method("parse", (date,), Some(&kw))?;
            }
            defaults.set_item(name, tz.call_method1("convert_to_utc", (date,))?)?;
        }
        dag.setattr(
            name,
            tz.call_method1("convert_to_utc", (dag.getattr(name)?,))?,
        )?;
    }
    if !dag.getattr("access_control")?.is_none() {
        let warning = "DAG.access_control is deprecated and is only read when the configured auth manager is the FAB auth manager";
        let category = attr(py, "airflow.sdk.exceptions", "RemovedInAirflow4Warning")?;
        py.import("warnings")?
            .call_method1("warn", (warning, category, 2))?;
    }
    Ok(())
}
#[pyfunction]
fn validate(dag: Obj<'_>) -> PyResult<()> {
    dag.getattr("timetable")?.call_method0("validate")?;
    dag.call_method0("validate_setup_teardown")?;
    attr(dag.py(), LOOP, "check_expansions_over_loop_tasks")?.call1((&dag,))?;
    owner_links(&dag.getattr("owner_links")?)
}
#[pyfunction]
fn validate_setup_teardown(dag: Obj<'_>) -> PyResult<()> {
    for t in dag.getattr("tasks")?.try_iter()? {
        let t = t?;
        if t.getattr("is_setup")?.is_truthy()? {
            for child in t.getattr("downstream_list")?.try_iter()? {
                let child = child?;
                if !child.getattr("is_teardown")?.is_truthy()?
                    && !child.getattr("trigger_rule")?.eq("all_success")?
                {
                    return Err(PyValueError::new_err(
                        "Setup tasks must be followed with trigger rule ALL_SUCCESS.",
                    ));
                }
            }
        }
    }
    Ok(())
}

#[pyfunction(signature=(dag_id_or_func=None,__DAG_class=None,__warnings_stacklevel_delta=2,**decorator_kwargs))]
#[allow(non_snake_case)]
fn dag<'p>(
    py: Python<'p>,
    dag_id_or_func: Option<Obj<'p>>,
    __DAG_class: Option<Obj<'p>>,
    __warnings_stacklevel_delta: i32,
    decorator_kwargs: Option<Bound<'p, PyDict>>,
) -> PyResult<Obj<'p>> {
    let cls = match __DAG_class {
        Some(c) => c,
        None => attr(py, MODULE_PATH, "DAG")?,
    };
    let kwargs = decorator_kwargs.unwrap_or_else(|| PyDict::new(py));
    let id = if kwargs.contains("dag_id")? {
        kwargs.call_method1("pop", ("dag_id",))?
    } else if let Some(ref name) = dag_id_or_func
        && name.is_instance_of::<PyString>()
        && name.call_method0("strip")?.is_truthy()?
    {
        name.clone()
    } else {
        py.None().into_bound(py)
    };
    let wrapper = attr(py, "functools", "partial")?.call1((
        wrap_pyfunction!(decorate, py)?,
        cls,
        id,
        kwargs,
    ))?;
    if let Some(func) = dag_id_or_func
        && func.is_callable()
    {
        return wrapper.call1((func,));
    }
    Ok(wrapper)
}
#[pyfunction]
fn decorate<'p>(cls: Obj<'p>, id: Obj<'p>, options: Obj<'p>, func: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = cls.py();
    let id = if id.is_none() {
        func.getattr("__name__")?
    } else {
        id
    };
    let factory = attr(py, "functools", "partial")?.call1((
        wrap_pyfunction!(build, py)?,
        cls,
        id,
        options,
        &func,
    ))?;
    attr(py, "functools", "update_wrapper")?.call1((factory, func))
}
#[pyfunction(signature=(cls,id,options,func,/,*args,**kwargs))]
fn build<'p>(
    cls: Obj<'p>,
    id: Obj<'p>,
    options: Bound<'p, PyDict>,
    func: Obj<'p>,
    args: &Bound<'p, PyTuple>,
    kwargs: Option<&Bound<'p, PyDict>>,
) -> PyResult<Obj<'p>> {
    let py = cls.py();
    let sig = attr(py, "inspect", "signature")?
        .call1((&func,))?
        .call_method("bind", args, kwargs)?;
    sig.call_method0("apply_defaults")?;
    let dag = cls.call((id,), Some(&options))?;
    dag.call_method0("__enter__")?;
    let result = (|| -> PyResult<()> {
        let doc = func.getattr("__doc__")?;
        if doc.is_truthy()? && !dag.getattr("doc_md")?.is_truthy()? {
            dag.setattr("doc_md", doc)?;
        }
        dag.setattr(
            "fileloc",
            py.import("sys")?
                .call_method0("_getframe")?
                .getattr("f_code")?
                .getattr("co_filename")?,
        )?;
        let params = PyDict::new(py);
        for (key, val) in sig.getattr("arguments")?.cast::<PyDict>()?.iter() {
            params.set_item(&key, dag.call_method1("param", (&key, val))?)?;
        }
        let value = func.call((), Some(&params))?;
        if valid_result(&value)? {
            dag.call_method1("add_result", (value,))?;
        }
        Ok(())
    })();
    dag.call_method1("__exit__", (py.None(), py.None(), py.None()))?;
    result?;
    Ok(dag)
}

#[pyfunction(signature=(dag,name,*args,**kwargs))]
fn param<'p>(
    dag: Obj<'p>,
    name: Obj<'p>,
    args: &Bound<'p, PyTuple>,
    kwargs: Option<&Bound<'p, PyDict>>,
) -> PyResult<Obj<'p>> {
    let py = dag.py();
    let mut all = vec![dag, name];
    all.extend(args.iter());
    attr(py, PARAM, "DagParam")?.call(PyTuple::new(py, all)?, kwargs)
}
fn valid_result(value: &Obj<'_>) -> PyResult<bool> {
    Ok(value.is_instance(&attr(
        value.py(),
        "airflow.sdk.definitions.xcom_arg",
        "PlainXComArg",
    )?)? && value.getattr("key")?.eq("return_value")?)
}
#[pyfunction]
fn add_result<'p>(_dag: Obj<'p>, xcom_arg: Obj<'p>) -> PyResult<Obj<'p>> {
    if !valid_result(&xcom_arg)? {
        return Err(PyValueError::new_err(
            "Only plain return value can be used as dag result",
        ));
    }
    let op = xcom_arg.getattr("operator")?;
    attr(op.py(), LOOP, "check_dag_result_outside_loop")?.call1((&op,))?;
    op.setattr("returns_dag_result", true)?;
    Ok(xcom_arg)
}

#[pyfunction]
fn tasks(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    dag.py()
        .import("builtins")?
        .call_method1("list", (dag.getattr("task_dict")?.call_method0("values")?,))
}
#[pyfunction]
fn set_tasks(_dag: Obj<'_>, _val: Obj<'_>) -> PyResult<()> {
    Err(PyAttributeError::new_err(
        "DAG.tasks can not be modified. Use dag.add_task() instead.",
    ))
}
#[pyfunction]
fn task_ids(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    dag.py()
        .import("builtins")?
        .call_method1("list", (dag.getattr("task_dict")?,))
}
#[pyfunction]
fn task_group_dict(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    let groups = dag
        .getattr("task_group")?
        .call_method0("get_task_group_dict")?;
    groups.call_method1("pop", (dag.py().None(), dag.py().None()))?;
    Ok(groups)
}
#[pyfunction]
fn has_task(dag: Obj<'_>, task_id: Obj<'_>) -> PyResult<bool> {
    dag.getattr("task_dict")?.contains(task_id)
}
#[pyfunction]
fn has_task_group(dag: Obj<'_>, task_group_id: Obj<'_>) -> PyResult<bool> {
    dag.getattr("task_group_dict")?.contains(task_group_id)
}
#[pyfunction]
fn get_task<'p>(dag: Obj<'p>, task_id: Obj<'p>) -> PyResult<Obj<'p>> {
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
fn __getitem__<'p>(dag: Obj<'p>, node_id: Obj<'p>) -> PyResult<Obj<'p>> {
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
fn task(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = dag.py();
    let kw = PyDict::new(py);
    kw.set_item("dag", dag)?;
    attr(py, "functools", "partial")?.call(
        (attr(py, "airflow.sdk.definitions.decorators", "task")?,),
        Some(&kw),
    )
}
#[pyfunction]
fn add_task(dag: Obj<'_>, task: Obj<'_>) -> PyResult<()> {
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
fn add_tasks(dag: Obj<'_>, tasks: Obj<'_>) -> PyResult<()> {
    for t in tasks.try_iter()? {
        dag.call_method1("add_task", (t?,))?;
    }
    Ok(())
}
#[pyfunction]
fn _remove_task(dag: Obj<'_>, task_id: Obj<'_>) -> PyResult<()> {
    let task = dag.getattr("task_dict")?.call_method1("pop", (task_id,))?;
    let group = task.getattr("task_group")?;
    if group.is_truthy()? {
        group.call_method1("_remove", (task,))?;
    }
    Ok(())
}
#[pyfunction]
fn set_dependency(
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
fn roots(dag: Obj<'_>) -> PyResult<Vec<Obj<'_>>> {
    filtered(dag, "upstream_list", false)
}
#[pyfunction]
fn leaves(dag: Obj<'_>) -> PyResult<Vec<Obj<'_>>> {
    filtered(dag, "downstream_list", false)
}
#[pyfunction]
fn teardowns(dag: Obj<'_>) -> PyResult<Vec<Obj<'_>>> {
    filtered(dag, "is_teardown", true)
}
#[pyfunction]
fn tasks_upstream_of_teardowns(dag: Obj<'_>) -> PyResult<Vec<Obj<'_>>> {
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
fn folder(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    dag.py()
        .import("os.path")?
        .call_method1("dirname", (dag.getattr("fileloc")?,))
}
#[pyfunction]
fn owner(dag: Obj<'_>) -> PyResult<Obj<'_>> {
    let owners = PySet::empty(dag.py())?;
    for t in dag.getattr("tasks")?.try_iter()? {
        owners.add(t?.getattr("owner")?)?;
    }
    PyString::new(dag.py(), ", ").call_method1("join", (owners,))
}
#[pyfunction]
fn resolve_template_files(dag: Obj<'_>) -> PyResult<()> {
    for t in dag.getattr("tasks")?.try_iter()? {
        let t = t?;
        if t.hasattr("resolve_template_files")? {
            t.call_method0("resolve_template_files")?;
        }
    }
    Ok(())
}
#[pyfunction(signature=(dag,*,force_sandboxed=false))]
fn get_template_env(dag: Obj<'_>, force_sandboxed: bool) -> PyResult<Obj<'_>> {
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
fn get_edge_info<'p>(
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
fn set_edge_info(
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
fn topological_sort(dag: Obj<'_>) -> PyResult<Bound<'_, PyTuple>> {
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
fn check_cycle(dag: Obj<'_>) -> PyResult<()> {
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
fn __deepcopy__<'p>(dag: Obj<'p>, memo: Obj<'p>) -> PyResult<Obj<'p>> {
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
fn partial_subset<'p>(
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

// DAG.test scheduling for a fresh, isolated Airflow test run.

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

fn sql_error(error: rusqlite::Error) -> PyErr {
    PyRuntimeError::new_err(error.to_string())
}

struct Task {
    parents: HashSet<String>,
    rule: String,
    setup: bool,
    counts_for_run: bool,
    mapped: bool,
    group: Option<String>,
}

struct Slot {
    id: String,
    task: String,
    index: i64,
    state: Option<String>,
    decision: Value,
}

impl Slot {
    fn excludes(&self, child: &str) -> bool {
        let contains = |values: &Vec<Value>| values.iter().any(|v| v == child);
        self.decision["skipped"].as_array().is_some_and(contains)
            || self.decision["followed"]
                .as_array()
                .is_some_and(|values| !contains(values))
    }

    fn next(
        &self,
        graph: &HashMap<String, Task>,
        slots: &[Slot],
    ) -> PyResult<Option<&'static str>> {
        let task = &graph[&self.task];
        if task.parents.is_empty() {
            return Ok(Some("queued"));
        }
        let mut waiting = false;
        let (mut successes, mut failures, mut skipped, mut direct_failed) = (0, 0, 0, 0);
        let (mut setups, mut setup_successes) = (0, 0);
        for parent in &task.parents {
            // Siblings in a mapped group share an index, not a physical region ID.
            let source = graph
                .get(parent)
                .ok_or_else(|| PyRuntimeError::new_err("unknown upstream task"))?;
            let paired = task.group.is_some() && task.group == source.group;
            let mut found = false;
            for upstream in slots.iter().filter(|s| {
                s.task == *parent && (!paired || self.index < 0 || s.index == self.index)
            }) {
                found = true;
                if source.setup {
                    setups += 1;
                }
                match upstream.state.as_deref() {
                    Some("failed") => {
                        failures += 1;
                        direct_failed += 1;
                    }
                    Some("upstream_failed") => failures += 1,
                    Some("skipped") => skipped += 1,
                    Some("success") => {
                        if upstream.excludes(&self.task) {
                            return Ok(Some("skipped"));
                        }
                        successes += 1;
                        if source.setup {
                            setup_successes += 1;
                        }
                    }
                    _ => waiting = true,
                }
            }
            if !found {
                return Err(PyRuntimeError::new_err("unresolved mapped dependency"));
            }
        }
        let rule = task.rule.as_str();
        let failed = "upstream_failed";
        let skip = "skipped";
        let ready = "queued";
        Ok(Some(match rule {
            "always" => ready,
            "one_success" if successes > 0 => ready,
            "one_failed" if failures > 0 => ready,
            "one_done" if successes + direct_failed > 0 => ready,
            _ if waiting => return Ok(None),
            "one_success" if failures > 0 => failed,
            "one_success" | "one_failed" | "one_done" => skip,
            "all_success" | "none_failed" | "none_failed_min_one_success" if failures > 0 => failed,
            "all_success" | "none_skipped" if skipped > 0 => skip,
            "none_failed_min_one_success" if successes == 0 => skip,
            "all_failed" if successes + skipped > 0 => skip,
            "all_skipped" if successes + failures > 0 => skip,
            "all_done_min_one_success" if successes == 0 => {
                if failures > 0 {
                    failed
                } else {
                    skip
                }
            }
            "all_done_setup_success" if setups > 0 && setup_successes == 0 => {
                if failures > 0 {
                    failed
                } else {
                    skip
                }
            }
            "all_done"
            | "all_success"
            | "all_failed"
            | "all_skipped"
            | "none_failed"
            | "none_skipped"
            | "all_done_min_one_success"
            | "all_done_setup_success"
            | "none_failed_min_one_success" => ready,
            _ => {
                return Err(PyNotImplementedError::new_err(format!(
                    "unknown trigger rule {rule}"
                )));
            }
        }))
    }
}

fn read_slots(db: &Connection, run: i64) -> rusqlite::Result<Vec<Slot>> {
    db.prepare(
        "SELECT t.id,t.task_id,t.region_index,t.state,x.value
         FROM dag_run r JOIN task_instance t USING(dag_id,run_id)
         LEFT JOIN xcom_v2 x ON x.task_instance_id=t.id AND x.key='skipmixin_key'
         WHERE r.id=? AND r.state='running' AND r.triggered_by='TEST' AND t.working_set IS TRUE",
    )?
    .query_map([run], |row| {
        let decision = row
            .get::<_, Option<String>>(4)?
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    4,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?
            .unwrap_or(Value::Null);
        Ok(Slot {
            id: row.get(0)?,
            task: row.get(1)?,
            index: row.get(2)?,
            state: row.get(3)?,
            decision,
        })
    })?
    .collect()
}

// Runtime mapping starts with one placeholder per physical region. Use the
// producer's committed XCom metadata, without loading its return value.
fn input_length(db: &Connection, run: i64, value: &Bound<'_, PyAny>) -> PyResult<usize> {
    let py = value.py();
    let args = py.import("airflow.sdk.definitions.xcom_arg")?;
    if value.is_instance(&args.getattr("PlainXComArg")?)? {
        let id = value
            .getattr("operator")?
            .getattr("task_id")?
            .extract::<String>()?;
        let key = value.getattr("key")?.extract::<String>()?;
        return db
            .query_row(
                "SELECT CASE WHEN max(t.region_index)>=0 THEN count(x.id)
 ELSE coalesce(max(x.mapped_length),max(json_array_length(x.value)),0) END
 FROM dag_run r JOIN task_instance t USING(dag_id,run_id)
 LEFT JOIN xcom_v2 x ON x.task_instance_id=t.id AND x.key=?
 WHERE r.id=? AND t.task_id=? AND t.working_set IS TRUE AND t.state='success'",
                params![key, run, id],
                |r| r.get(0),
            )
            .map_err(sql_error);
    }
    if value.is_instance(&args.getattr("MapXComArg")?)? {
        return input_length(db, run, &value.getattr("arg")?);
    }
    if value.is_instance(&args.getattr("ConcatXComArg")?)?
        || value.is_instance(&args.getattr("ZipXComArg")?)?
    {
        let lengths = value
            .getattr("args")?
            .try_iter()?
            .map(|v| input_length(db, run, &v?))
            .collect::<PyResult<Vec<_>>>()?;
        if !value.hasattr("fillvalue")? {
            return Ok(lengths.into_iter().sum());
        }
        let shortest = value.getattr("fillvalue")?.is(py
            .import("airflow.sdk.definitions._internal.types")?
            .getattr("NOTSET")?);
        return Ok(if shortest {
            lengths.into_iter().min()
        } else {
            lengths.into_iter().max()
        }
        .unwrap_or(0));
    }
    value.len()
}

fn expand(db: &Connection, run: i64, dag: &Bound<'_, PyAny>, slot: &Slot) -> PyResult<()> {
    let task = dag.call_method1("get_task", (&slot.task,))?;
    let input = if task.hasattr("_get_specified_expand_input")? {
        task.call_method0("_get_specified_expand_input")?
    } else {
        task.call_method0("get_closest_mapped_task_group")?
            .getattr("_expand_input")?
    };
    let value = input.getattr("value")?;
    let count = if let Ok(d) = value.cast::<PyDict>() {
        d.iter().try_fold(1usize, |n, (_, v)| {
            n.checked_mul(input_length(db, run, &v)?)
                .ok_or_else(|| PyRuntimeError::new_err("mapped length overflow"))
        })?
    } else {
        input_length(db, run, &value)?
    };
    if count == 0 {
        db.execute("UPDATE task_instance SET state='skipped',start_date=CURRENT_TIMESTAMP,end_date=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP WHERE id=?", [&slot.id]).map_err(sql_error)?;
        return Ok(());
    }
    db.execute(
        "UPDATE task_instance SET region_index=0 WHERE id=?",
        [&slot.id],
    )
    .map_err(sql_error)?;
    let mut insert = db.prepare(
        "INSERT INTO task_instance
 (id,region_index,task_id,dag_id,run_id,region_id,try_number,max_tries,working_set,
     hostname,unixname,pool,pool_slots,queue,priority_weight,operator,custom_operator_name,
     is_stub,executor,executor_config,updated_at,context_carrier,task_display_name,dag_version_id)
 SELECT ?,?,task_id,dag_id,run_id,region_id,try_number,max_tries,working_set,
     hostname,unixname,pool,pool_slots,queue,priority_weight,operator,custom_operator_name,
     is_stub,executor,executor_config,CURRENT_TIMESTAMP,context_carrier,task_display_name,dag_version_id
 FROM task_instance WHERE id=?").map_err(sql_error)?;
    for index in 1..count {
        let id = uuid::Uuid::now_v7().simple().to_string();
        insert
            .execute(params![id, index, slot.id])
            .map_err(sql_error)?;
    }
    Ok(())
}

fn remaining_delay(db: &Connection, dag: &Bound<'_, PyAny>, slot: &Slot) -> PyResult<f64> {
    let task = dag.call_method1("get_task", (&slot.task,))?;
    let (deadline, seconds, attempt, logical): (Option<f64>, Option<f64>, i64, Option<String>) = db
        .query_row(
            "SELECT unixepoch(t.retry_at,'subsec')-unixepoch('now','subsec'),
 t.retry_delay_override,t.try_number-1,r.logical_date
 FROM task_instance t JOIN dag_run r USING(dag_id,run_id) WHERE t.id=?",
            [&slot.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(sql_error)?;
    if let Some(remaining) = deadline {
        return Ok(remaining);
    }
    let delay = if let Some(seconds) = seconds {
        seconds
    } else {
        let mut delay = task
            .getattr("retry_delay")?
            .call_method0("total_seconds")?
            .extract::<f64>()?;
        let factor = task
            .getattr("retry_exponential_backoff")?
            .extract::<f64>()?;
        if factor > 0. && factor != 1. {
            let py = dag.py();
            let cap = py
                .import("airflow.sdk.definitions._internal.abstractoperator")?
                .getattr("MAX_RETRY_DELAY")?
                .extract::<f64>()?;
            let min = (delay * factor.powf((attempt - 1) as f64))
                .ceil()
                .clamp(1., cap) as u64;
            let date = py
                .import("riir_airflow._dag_test")?
                .call_method1("_datetime", (logical,))?;
            let seed = format!("{}#{}#{date}#{attempt}", dag.getattr("dag_id")?, slot.task);
            let digest = py
                .import("hashlib")?
                .call_method1("sha1", (seed.as_bytes(),))?
                .call_method0("digest")?
                .extract::<Vec<u8>>()?;
            let jitter = digest
                .iter()
                .fold(0u64, |acc, b| (acc * 256 + u64::from(*b)) % min);
            delay = cap.min((min + jitter) as f64);
            let max = task.getattr("max_retry_delay")?;
            if max.is_truthy()? {
                delay = delay.min(max.call_method0("total_seconds")?.extract()?)
            }
        }
        delay
    };
    db.execute(
        "UPDATE task_instance AS t SET retry_at=strftime('%Y-%m-%d %H:%M:%f',
 coalesce((SELECT prev.end_date FROM task_instance prev
 WHERE prev.dag_id=t.dag_id AND prev.run_id=t.run_id AND prev.task_id=t.task_id
 AND prev.region_id=t.region_id AND prev.region_index=t.region_index
 AND prev.try_number=t.try_number-1),'now'),? || ' seconds')
 WHERE id=? AND state='up_for_retry'",
        params![delay, slot.id],
    )
    .map_err(sql_error)?;
    db.query_row("SELECT unixepoch(retry_at,'subsec')-unixepoch('now','subsec') FROM task_instance WHERE id=?", [&slot.id],|r|r.get(0)).map_err(sql_error)
}

fn open_database(database: &str) -> PyResult<Connection> {
    let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(sql_error)?;
    // Airflow retains pooled Python SQLite connections across DAG.test calls.
    // Let their SQLite runtime own the final WAL checkpoint and unlink.
    db.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .map_err(sql_error)?;
    Ok(db)
}

#[pyfunction(signature=(database,id,method=None,kwargs=None))]
pub(crate) fn _queue_inline_task(
    database: &str,
    id: &str,
    method: Option<&str>,
    kwargs: Option<&str>,
) -> PyResult<()> {
    let db = open_database(database)?;
    let changed = db.execute(
        "UPDATE task_instance SET state='queued',queued_dttm=CURRENT_TIMESTAMP,
        updated_at=CURRENT_TIMESTAMP,next_method=?,next_kwargs=?,trigger_id=NULL,trigger_timeout=NULL
        WHERE id=? AND working_set IS TRUE AND (? IS NULL OR state='deferred')",
        params![method,kwargs,id,method]).map_err(sql_error)?;
    if changed != 1 {
        return Err(PyRuntimeError::new_err(
            "cannot queue inactive task attempt",
        ));
    }
    Ok(())
}

fn dispatch(
    db: &Connection,
    id: &str,
    executor: &Bound<'_, PyAny>,
    queue: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let (payload, path, bundle): (String, String, String) = db
        .query_row(
            "SELECT json_object('id',t.id,'task_id',t.task_id,'dag_id',t.dag_id,'run_id',t.run_id,
           'try_number',t.try_number,'dag_version_id',t.dag_version_id,'queue',t.queue,
           'pool_slots',t.pool_slots,'priority_weight',coalesce(t.priority_weight,0),
           'map_index',t.region_index,'region_id',CASE WHEN t.region_index>=0 THEN t.region_id END,
           'region_index',CASE WHEN t.region_index>=0 THEN t.region_index END,
           'context_carrier',json(t.context_carrier)),d.relative_fileloc,d.bundle_name
         FROM task_instance t JOIN dag d USING(dag_id) WHERE t.id=? AND t.state='queued'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(sql_error)?;
    queue.call1((executor, payload, path, bundle))?;
    Ok(())
}

fn heartbeat(
    db: &Connection,
    executor: &Bound<'_, PyAny>,
    pending: &mut HashSet<String>,
) -> PyResult<bool> {
    executor.call_method0("heartbeat")?;
    let events = executor.call_method0("get_event_buffer")?;
    let mut finished = false;
    for (key, event) in events.cast::<PyDict>()?.iter() {
        let state: String = event.get_item(0)?.extract()?;
        if !matches!(state.as_str(), "success" | "failed") {
            continue;
        }
        let id: String = key.getattr("id")?.getattr("hex")?.extract()?;
        if pending.remove(&id) {
            // A successful worker exit alone cannot establish task success.
            // Preserve the terminal result committed through the execution API.
            db.execute("UPDATE task_instance SET state='failed',end_date=CURRENT_TIMESTAMP,
                updated_at=CURRENT_TIMESTAMP WHERE id=? AND working_set IS TRUE AND state IN ('queued','running')",
                [id]).map_err(sql_error)?;
            finished = true;
        }
    }
    Ok(finished)
}

#[pyfunction]
pub(crate) fn _run_test_tasks(
    database: &str,
    run: i64,
    dag: &Bound<'_, PyAny>,
    executor: &Bound<'_, PyAny>,
    queue: &Bound<'_, PyAny>,
    wait: &Bound<'_, PyAny>,
    pattern: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let mut graph = HashMap::new();
    for task in dag.getattr("tasks")?.try_iter()? {
        let task = task?;
        let group = task.call_method0("get_closest_mapped_task_group")?;
        graph.insert(
            task.getattr("task_id")?.extract::<String>()?,
            Task {
                rule: task.getattr("trigger_rule")?.extract()?,
                setup: task.getattr("is_setup")?.is_truthy()?,
                parents: task.getattr("upstream_task_ids")?.extract()?,
                counts_for_run: !task.getattr("is_teardown")?.is_truthy()?
                    || task.getattr("on_failure_fail_dagrun")?.is_truthy()?,
                group: if group.is_none() {
                    None
                } else {
                    group.getattr("group_id")?.extract()?
                },
                mapped: task.call_method0("get_needs_expansion")?.is_truthy()?,
            },
        );
    }
    // Ordinary teardowns neither decide the outcome nor mask upstream failures.
    // Airflow falls back to physical leaves for a teardown-only DAG.
    let teardown_only = graph.values().all(|task| !task.counts_for_run);
    let candidates = graph
        .iter()
        .filter(|(_, task)| teardown_only || task.counts_for_run);
    let mut leaves: HashSet<_> = candidates.clone().map(|(id, _)| id).collect();
    for (_, task) in candidates {
        for parent in &task.parents {
            leaves.remove(parent);
        }
    }
    let mut db = open_database(database)?;
    let mut pending = HashSet::new();
    loop {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let slots = read_slots(&tx, run).map_err(sql_error)?;
        if slots.iter().map(|s| &s.task).collect::<HashSet<_>>().len() != graph.len() {
            return Err(PyRuntimeError::new_err("unexpected DAG test working set"));
        }
        let mut retry_in = f64::INFINITY;
        let mut ready = vec![];
        let mut changed = false;
        let mut done = true;
        let mut failed = false;
        for slot in &slots {
            let task = graph
                .get(&slot.task)
                .ok_or_else(|| PyRuntimeError::new_err("unknown task"))?;
            match slot.state.as_deref() {
                Some("failed" | "upstream_failed") => failed |= leaves.contains(&slot.task),
                Some("skipped" | "success") => (),
                Some("queued" | "running") => done = false,
                None | Some("up_for_retry") => {
                    done = false;
                    if slot.state.is_some() {
                        let delay = remaining_delay(&tx, dag, slot)?;
                        if delay > 0. {
                            retry_in = retry_in.min(delay);
                            continue;
                        }
                    }
                    if let Some(state) = slot.next(&graph, &slots)? {
                        if state == "queued" && task.mapped && slot.index < 0 {
                            expand(&tx, run, dag, slot)?;
                        } else if state == "queued"
                            && executor.is_none()
                            && !pattern.is_none()
                            && !pattern.call_method1("fullmatch", (&slot.task,))?.is_none()
                        {
                            tx.execute("UPDATE task_instance SET state='success',try_number=max(1,try_number),
                                start_date=CURRENT_TIMESTAMP,end_date=CURRENT_TIMESTAMP,
                                updated_at=CURRENT_TIMESTAMP,duration=0 WHERE id=?",[&slot.id]).map_err(sql_error)?;
                        } else if state == "queued" {
                            tx.execute("UPDATE task_instance SET state='queued',try_number=max(1,try_number),retry_at=NULL,
                                scheduled_dttm=CURRENT_TIMESTAMP,queued_dttm=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP WHERE id=?",
                                [&slot.id]).map_err(sql_error)?;
                            ready.push(&slot.id);
                        } else {
                            tx.execute("UPDATE task_instance SET state=?,start_date=CURRENT_TIMESTAMP,
                                end_date=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP,duration=0 WHERE id=?",
                                params![state,slot.id]).map_err(sql_error)?;
                        }
                        changed = true;
                    }
                }
                Some(state) => {
                    return Err(PyNotImplementedError::new_err(format!(
                        "unsupported DAG test state {state}"
                    )));
                }
            }
        }
        if done && pending.is_empty() {
            tx.execute("UPDATE dag_run SET state=?,end_date=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP,
                last_scheduling_decision=CURRENT_TIMESTAMP WHERE id=? AND state='running'",
                params![if failed {"failed"} else {"success"},run]).map_err(sql_error)?;
            tx.commit().map_err(sql_error)?;
            return Ok(());
        }
        tx.commit().map_err(sql_error)?;
        for id in ready {
            dispatch(&db, id, executor, queue)?;
            if !executor.is_none() {
                pending.insert(id.clone());
            }
        }
        if !pending.is_empty() {
            if !heartbeat(&db, executor, &mut pending)? && !changed {
                wait.call1((executor,))?;
            }
        } else if !changed && retry_in.is_finite() {
            dag.py()
                .import("threading")?
                .call_method0("Event")?
                .call_method1("wait", (retry_in,))?;
        } else if !changed {
            return Err(PyRuntimeError::new_err("DAG test cannot make progress"));
        }
    }
}
