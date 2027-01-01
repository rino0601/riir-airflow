use super::timetables::interval::delta_type;
use crate::compat::definition_context as scope;
use crate::compat::python::sdk::definitions::taskgroup as groups;
use crate::compat::timezone::{datetime, register_default, utc_date};
use crate::dag_test::{self, Backoff, Input, Runtime, Task};
use pyo3::exceptions::{
    PyAttributeError, PyNotImplementedError, PyRuntimeError, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFrozenSet, PyList, PySet, PyString, PyTuple};
use std::collections::HashMap;

type Obj<'p> = Bound<'p, PyAny>;
pub const MODULE_PATH: &str = "airflow.sdk.definitions.dag";
const PARAM: &str = "airflow.sdk.definitions.param";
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
    Ok(m)
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(dag, m)?)?;
    m.add_function(wrap_pyfunction!(_create_timetable, m)?)?;
    m.add_function(wrap_pyfunction!(_run_task, m)?)?;
    m.add("__all__", vec!["DAG", "dag"])?;
    m.add("TAG_MAX_LEN", 100)?;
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
    register_default(m)?;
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
    scope::push_dag(&dag);
    Ok(dag)
}
#[pyfunction]
fn __exit__(dag: Obj<'_>, _ty: Obj<'_>, _err: Obj<'_>, _tb: Obj<'_>) -> PyResult<()> {
    scope::pop_dag(dag.py())?;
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
    let config = wrap_pyfunction!(config_value, m)?;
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
                let f = partial.call1((&config, "getint", "core", format!("{name}_per_dag")))?;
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
                    partial.call1((&config, "getboolean", section, key))?,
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
            let default = attr(py, MODULE_PATH, "_default_timezone")?;
            let mut date = dag
                .getattr("default_args")?
                .call_method1("get", ("start_date",))?;
            if name == "timezone" && !dag.getattr("start_date")?.is_none() {
                date = dag.getattr("start_date")?;
            }
            if !date.is_none() && !date.is_instance(&attr(py, "datetime", "datetime")?)? {
                date = parse_date(date, &default)?;
                if name == "start_date" {
                    dag.getattr("default_args")?.set_item("start_date", &date)?;
                }
            }
            if name == "start_date" {
                return Ok(date);
            }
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
        const SIMPLE: &str = "airflow.sdk.definitions.timetables.simple";
        match py.import(SIMPLE) {
            Ok(module) => return module.getattr(name)?.call0(),
            Err(error)
                if error.is_instance_of::<pyo3::exceptions::PyModuleNotFoundError>(py)
                    && error.value(py).getattr("name")?.eq(SIMPLE)? =>
            {
                let timetable =
                    attr(py, "airflow.sdk.bases.timetable", "BaseTimetable")?.call0()?;
                timetable.setattr("can_be_scheduled", !interval.is_none())?;
                if name == "ContinuousTimetable" {
                    timetable.setattr("active_runs_limit", 1)?;
                }
                return Ok(timetable);
            }
            Err(error) => return Err(error),
        }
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
            crate::compat::dag_node::validate_key(&v, crate::dag_graph::KeyKind::TaskOrDag)?;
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

fn parse_date<'p>(date: Obj<'p>, zone: &Obj<'p>) -> PyResult<Obj<'p>> {
    let kw = PyDict::new(date.py());
    kw.set_item("tz", zone)?;
    kw.set_item("strict", false)?;
    date.py()
        .import("pendulum")?
        .call_method("parse", (date,), Some(&kw))
}

#[pyfunction]
fn __attrs_post_init__(dag: Obj<'_>) -> PyResult<()> {
    let py = dag.py();
    let default = attr(py, MODULE_PATH, "_default_timezone")?;
    let defaults = dag.getattr("default_args")?;
    for name in ["start_date", "end_date"] {
        if defaults.contains(name)? {
            let mut date = defaults.get_item(name)?;
            if date.is_instance_of::<PyString>() {
                date = parse_date(date, &dag.getattr("timezone")?)?;
            }
            defaults.set_item(name, utc_date(date, &default)?)?;
        }
        dag.setattr(name, utc_date(dag.getattr(name)?, &default)?)?;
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
    groups::check_expansions(&dag)?;
    owner_links(&dag.getattr("owner_links")?)
}
#[pyfunction]
fn validate_setup_teardown(dag: Obj<'_>) -> PyResult<()> {
    if !crate::dag_graph::valid_setup_dependencies(
        dag.getattr("tasks")?.try_iter()?,
        |task| task.getattr("is_setup")?.is_truthy(),
        |task| task.getattr("downstream_list")?.try_iter(),
        |task| task.getattr("is_teardown")?.is_truthy(),
        |task, rule| task.getattr("trigger_rule")?.eq(rule),
    )? {
        return Err(PyValueError::new_err(
            "Setup tasks must be followed with trigger rule ALL_SUCCESS.",
        ));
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
    groups::check_result(&op)?;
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
        let group = scope::current_group(py, Some(&dag))?;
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
    let native = !force_sandboxed && dag.getattr("render_template_as_native_obj")?.is_truthy()?;
    crate::compat::templater::environment(dag.py(), Some(&dag), Some(native))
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
    let py = dag.py();
    let group = attr(py, "airflow.sdk.definitions.taskgroup", "TaskGroup")?;
    let tasks = crate::dag_graph::flatten(
        dag.getattr("task_group")?,
        |node| node.call_method0("topological_sort")?.try_iter(),
        |node| node.is_instance(&group),
    )?;
    PyTuple::new(py, tasks)
}
#[pyfunction]
fn check_cycle(dag: Obj<'_>) -> PyResult<()> {
    let py = dag.py();
    let mut tasks = vec![];
    for (key, t) in dag.getattr("task_dict")?.cast::<PyDict>()?.iter() {
        let id = key.extract::<String>()?;
        tasks.push((
            id,
            t.call_method0("get_direct_relative_ids")?
                .try_iter()?
                .map(|id| id?.extract::<String>())
                .collect::<PyResult<Vec<_>>>()?,
        ));
    }
    if let Some(node) = crate::dag_graph::faulty_task(&tasks) {
        return Err(exception(
            py,
            "AirflowDagCycleException",
            format!(
                "Cycle detected in Dag: {}. Faulty task: {node}",
                dag.getattr("dag_id")?
            ),
        )?);
    }
    let groups = dag
        .getattr("task_group")?
        .call_method0("get_task_group_dict")?;
    if groups.len()? > 1 {
        let kw = PyDict::new(py);
        kw.set_item("group_dict", &groups)?;
        let mut cycles = crate::dag_graph::GroupCycleReport::default();
        for g in groups.call_method0("values")?.try_iter()? {
            for cycle in g?
                .call_method("_find_dependency_cycles", (), Some(&kw))?
                .try_iter()?
            {
                cycles.record(&cycle?.extract::<Vec<String>>()?);
            }
        }
        if let Some(summary) = cycles.summary() {
            let message = format!("Dag '{}': {summary}", dag.getattr("dag_id")?);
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
    use crate::dag_graph::{Relatives, Subset};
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
            matched.push((id.extract()?, t));
        }
    }
    let keep = Subset {
        downstream: include_downstream,
        upstream: include_upstream,
        direct_upstream: include_direct_upstream,
    }
    .select(
        matched,
        |task| task.getattr("task_id")?.extract(),
        |task| task.getattr("is_setup")?.is_truthy(),
        |task| task.getattr("is_teardown")?.is_truthy(),
        |task, relation| {
            match relation {
                Relatives::Downstream => {
                    let opts = kw.copy()?;
                    opts.set_item("upstream", false)?;
                    task.call_method("get_flat_relatives", (), Some(&opts))?
                }
                Relatives::DirectDownstream => task.getattr("downstream_list")?,
                Relatives::Upstream => {
                    task.call_method("get_upstreams_follow_setups", (), Some(&kw))?
                }
                Relatives::SetupsAndTeardowns => {
                    task.call_method0("get_upstreams_only_setups_and_teardowns")?
                }
            }
            .try_iter()
        },
        |id| tasks.get_item(id)?.getattr("upstream_task_ids")?.extract(),
    )?;
    let result = attr(py, "copy", "deepcopy")?.call1((&dag,))?;
    let selected = result.getattr("task_dict")?;
    for id in selected.cast::<PyDict>()?.keys().extract::<Vec<String>>()? {
        if !keep.contains(&id) {
            selected.del_item(id)?;
        }
    }
    let root = result.getattr("task_group")?;
    let proxy = attr(py, "weakref", "proxy")?;
    crate::dag_graph::prune_group(
        &root,
        &keep,
        &|group| {
            let children = group.getattr("children")?;
            let parent = proxy.call1((group,))?;
            let keys = children.cast::<PyDict>()?.keys().extract::<Vec<String>>()?;
            Ok::<_, PyErr>(keys.into_iter().map(move |id| {
                let child = children.get_item(&id)?;
                let subgroup = if child.hasattr("children")? {
                    child.setattr("parent_group", &parent)?;
                    Some(child)
                } else {
                    None
                };
                Ok((id, subgroup))
            }))
        },
        &|group, id| {
            let task = selected.get_item(id)?;
            task.setattr("task_group", proxy.call1((group,))?)?;
            task.setattr("_dag", &result)?;
            group.getattr("children")?.set_item(id, task)
        },
        &|group, id| {
            group.getattr("children")?.del_item(id)?;
            group
                .getattr("used_group_ids")?
                .call_method1("discard", (id,))?;
            Ok(())
        },
    )?;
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

impl From<dag_test::Error> for PyErr {
    fn from(e: dag_test::Error) -> Self {
        match e {
            dag_test::Error::Sql(e) => PyRuntimeError::new_err(e.to_string()),
            dag_test::Error::Invalid(msg) => PyRuntimeError::new_err(msg),
            dag_test::Error::Unsupported(msg) => PyNotImplementedError::new_err(msg),
        }
    }
}

fn mapping_input(value: &Obj<'_>) -> PyResult<Input> {
    let py = value.py();
    let args = py.import("airflow.sdk.definitions.xcom_arg")?;
    if value.is_instance(&args.getattr("PlainXComArg")?)? {
        let id = value
            .getattr("operator")?
            .getattr("task_id")?
            .extract::<String>()?;
        let key = value.getattr("key")?.extract::<String>()?;

        return Ok(Input::XCom { id, key });
    }
    if value.is_instance(&args.getattr("MapXComArg")?)? {
        return mapping_input(&value.getattr("arg")?);
    }
    if value.is_instance(&args.getattr("ConcatXComArg")?)?
        || value.is_instance(&args.getattr("ZipXComArg")?)?
    {
        let inputs = value
            .getattr("args")?
            .try_iter()?
            .map(|v| mapping_input(&v?))
            .collect::<PyResult<Vec<_>>>()?;
        if !value.hasattr("fillvalue")? {
            return Ok(Input::Concat(inputs));
        }
        let shortest = value.getattr("fillvalue")?.is(py
            .import("airflow.sdk.definitions.param")?
            .getattr("NOTSET")?);

        return Ok(Input::Zip { inputs, shortest });
    }
    Ok(Input::Literal(value.len()?))
}

#[pyfunction]
#[pyo3(signature=(database,run,state=None))]
fn task_instances<'p>(
    py: Python<'p>,
    database: &str,
    run: i64,
    state: Option<Obj<'p>>,
) -> PyResult<Bound<'p, PyList>> {
    let rows = py
        .import("json")?
        .call_method1("loads", (dag_test::inline_tasks(database, run)?,))?;
    let namespace = attr(py, "types", "SimpleNamespace")?;
    let result = PyList::empty(py);
    for row in rows.try_iter()? {
        let row = row?;
        if let Some(filter) = &state {
            let current = row.get_item("state")?;
            if !(if filter.is_instance_of::<PyString>() {
                filter.eq(&current)?
            } else {
                filter.contains(&current)?
            }) {
                continue;
            }
        }
        result.append(namespace.call((), Some(row.cast::<PyDict>()?))?)?;
    }
    Ok(result)
}

fn callbacks(callbacks: Obj<'_>, context: &Bound<'_, PyDict>) -> PyResult<()> {
    if callbacks.is_none() {
        return Ok(());
    }
    let call = |callback: Obj<'_>| {
        if let Err(err) = callback.call1((context,)) {
            err.print(callback.py());
        }
    };
    if callbacks.is_callable() {
        call(callbacks);
    } else {
        for callback in callbacks.try_iter()? {
            call(callback?);
        }
    }
    Ok(())
}

fn run_view(py: Python<'_>, database: &str, run: i64) -> PyResult<Py<PyAny>> {
    let fields = py
        .import("json")?
        .call_method1("loads", (dag_test::inline_run(database, run)?,))?
        .cast_into::<PyDict>()?;
    for name in [
        "logical_date",
        "data_interval_start",
        "data_interval_end",
        "start_date",
        "end_date",
        "run_after",
        "partition_date",
    ] {
        let value = fields.as_any().get_item(name)?;
        fields.set_item(name, datetime(py, value.extract()?)?)?;
    }
    fields.set_item(
        "get_task_instances",
        attr(py, "functools", "partial")?.call1((
            wrap_pyfunction!(task_instances, py)?,
            database,
            run,
        ))?,
    )?;
    Ok(attr(py, "types", "SimpleNamespace")?
        .call((), Some(&fields))?
        .unbind())
}

#[pyclass(dict, module = "riir_airflow")]
pub(super) struct InlineTaskInstance(pub(super) dag_test::InlineInstance);

pub(super) fn current_instance(py: Python<'_>) -> PyResult<Option<Py<InlineTaskInstance>>> {
    let stack = crate::compat::python::sdk::execution_time::context::stack(py)?;
    let Some(context) = stack.iter().next_back() else {
        return Ok(None);
    };
    Ok(context
        .cast::<PyDict>()
        .ok()
        .map(|dict| dict.get_item("ti"))
        .transpose()?
        .flatten()
        .and_then(|ti| ti.cast_into::<InlineTaskInstance>().ok())
        .map(Bound::unbind))
}

fn encode_xcom(value: &Obj<'_>) -> PyResult<String> {
    let py = value.py();
    let options = PyDict::new(py);
    options.set_item("allow_nan", false)?;
    py.import("json")?
        .call_method("dumps", (value,), Some(&options))?
        .extract()
}

#[pymethods]
impl InlineTaskInstance {
    fn xcom_push(&self, key: &str, value: &Obj<'_>) -> PyResult<()> {
        Ok(self.0.push(key, &encode_xcom(value)?)?)
    }

    #[pyo3(signature=(task_ids=None,dag_id=None,key="return_value",include_prior_dates=false,*,map_indexes=None,default=None,run_id=None))]
    #[allow(clippy::too_many_arguments)]
    fn xcom_pull<'p>(
        &self,
        py: Python<'p>,
        task_ids: Option<Obj<'p>>,
        dag_id: Option<&str>,
        key: &str,
        include_prior_dates: bool,
        map_indexes: Option<Obj<'p>>,
        default: Option<Obj<'p>>,
        run_id: Option<&str>,
    ) -> PyResult<Obj<'p>> {
        let (tasks, single) = match task_ids {
            None => (vec![self.0.task.clone()], true),
            Some(t) if t.is_instance_of::<PyString>() => (vec![t.extract()?], true),
            Some(t) => (
                t.try_iter()?
                    .map(|v| v?.extract::<String>())
                    .collect::<PyResult<Vec<_>>>()?,
                false,
            ),
        };
        let (indexes, scalar) = match map_indexes {
            None => (vec![-1], true),
            Some(i) if i.is_instance_of::<pyo3::types::PyInt>() => (vec![i.extract()?], true),
            Some(i) => (
                i.try_iter()?
                    .map(|v| v?.extract::<i64>())
                    .collect::<PyResult<Vec<_>>>()?,
                false,
            ),
        };
        let values = PyList::empty(py);
        for task in tasks {
            for index in &indexes {
                match self
                    .0
                    .pull(&task, dag_id, run_id, key, include_prior_dates, *index)?
                {
                    Some(value) => {
                        values.append(py.import("json")?.call_method1("loads", (value,))?)?
                    }
                    None => values.append(default.as_ref())?,
                }
            }
        }
        if single && scalar {
            values.get_item(0)
        } else {
            Ok(values.into_any())
        }
    }
}

fn inline_context<'py>(
    database: &str,
    dag: &Obj<'py>,
    run: &Obj<'py>,
    fields: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyDict>> {
    let py = dag.py();
    let task = dag
        .call_method1("get_task", (fields.as_any().get_item("task_id")?,))?
        .call_method0("prepare_for_execution")?;
    let ti = Bound::new(
        py,
        InlineTaskInstance(dag_test::InlineInstance {
            database: database.to_owned(),
            id: fields.as_any().get_item("id")?.extract()?,
            task: fields.as_any().get_item("task_id")?.extract()?,
            dag: fields.as_any().get_item("dag_id")?.extract()?,
            run: fields.as_any().get_item("run_id")?.extract()?,
        }),
    )?;
    for key in ["id", "dag_version_id"] {
        fields.set_item(
            key,
            attr(py, "uuid", "UUID")?.call1((fields.as_any().get_item(key)?,))?,
        )?;
    }
    fields.set_item("task", &task)?;
    fields.set_item("dag_run", run)?;
    if !fields.contains("state")? {
        fields.set_item("state", "running")?;
    }
    ti.getattr("__dict__")?.call_method1("update", (fields,))?;
    let context = PyDict::new(py);
    context.set_item("dag", dag)?;
    context.set_item("task", &task)?;
    context.set_item("ti", &ti)?;
    context.set_item("task_instance", &ti)?;
    context.set_item("dag_run", run)?;
    let options = PyDict::new(py);
    options.set_item("suppress_exception", false)?;
    let params = attr(py, PARAM, "process_params")?
        .call((dag, &task, run.getattr("conf")?), Some(&options))?;
    context.set_item("params", params)?;
    context.set_item("test_mode", true)?;
    for key in [
        "run_id",
        "logical_date",
        "data_interval_start",
        "data_interval_end",
    ] {
        context.set_item(key, run.getattr(key)?)?;
    }
    let sdk_context = py.import("airflow.sdk.execution_time.context")?;
    context.set_item("macros", sdk_context.getattr("MacrosAccessor")?.call0()?)?;
    for name in ["inlets", "outlets", "map_index_template"] {
        context.set_item(name, task.getattr(name)?)?;
    }
    context.set_item(
        "outlet_events",
        sdk_context.getattr("OutletEventAccessors")?.call0()?,
    )?;
    context.set_item(
        "inlet_events",
        sdk_context
            .getattr("InletEventsAccessors")?
            .call1((task.getattr("inlets")?,))?,
    )?;
    let logical = run.getattr("logical_date")?;
    if !logical.is_none() {
        let ds: String = logical.call_method1("strftime", ("%Y-%m-%d",))?.extract()?;
        let ts: String = logical.call_method0("isoformat")?.extract()?;
        let compact = ds.replace('-', "");
        context.set_item("ds", ds)?;
        context.set_item("ds_nodash", &compact)?;
        context.set_item("ts", &ts)?;
        context.set_item(
            "ts_nodash",
            logical.call_method1("strftime", ("%Y%m%dT%H%M%S",))?,
        )?;
        context.set_item("ts_nodash_with_tz", ts.replace(['-', ':'], ""))?;
        context.set_item(
            "task_instance_key_str",
            format!(
                "{}__{}__{compact}",
                run.getattr("dag_id")?,
                task.getattr("task_id")?
            ),
        )?;
    }
    Ok(context)
}

fn run_operator(
    task: &Obj<'_>,
    context: &Bound<'_, PyDict>,
    can_retry: bool,
) -> PyResult<dag_test::InlineOutcome> {
    use dag_test::InlineOutcome;
    let py = task.py();
    let scope = attr(
        py,
        "airflow.sdk.execution_time.context",
        "set_current_context",
    )?
    .call1((context,))?;
    scope.call_method0("__enter__")?;
    let result = (|| -> PyResult<_> {
        let kwargs = PyDict::new(py);
        kwargs.set_item("context", context)?;
        task.call_method1("render_template_fields", (context,))?;
        // MappedOperator replaces the task in the context when it resolves this index.
        let task = context.as_any().get_item("task")?;
        let name = task.get_type().name()?;
        kwargs.set_item(
            format!("{name}__sentinel"),
            attr(py, "airflow.sdk.bases.operator", "ExecutorSafeguard")?
                .getattr("sentinel_value")?,
        )?;
        let before = task.getattr("_pre_execute_hook")?;
        if !before.is_none() {
            before.call1((context,))?;
        }
        task.call_method1("pre_execute", (context,))?;
        callbacks(task.getattr("on_execute_callback")?, context)?;
        let limit = task.getattr("execution_timeout")?;
        let value = if limit.is_none() {
            task.call_method("execute", (), Some(&kwargs))?
        } else {
            let seconds = limit.call_method0("total_seconds")?;
            let message = format!("Task execution exceeded {seconds}s");
            let result = if seconds.le(0)? {
                Err(exception(py, "AirflowTaskTimeout", message)?)
            } else {
                let timer = crate::compat::timeout::timer(seconds, message, true)?;
                let value = task.call_method("execute", (), Some(&kwargs));
                timer.call_method0("close")?;
                value
            };
            if let Err(error) = &result
                && error.is_instance(
                    py,
                    &attr(py, "airflow.sdk.exceptions", "AirflowTaskTimeout")?,
                )
            {
                task.call_method0("on_kill")?;
            }
            result?
        };
        let after = task.getattr("_post_execute_hook")?;
        if !after.is_none() {
            after.call1((context, &value))?;
        }
        task.call_method1("post_execute", (context, &value))?;
        let mut events = Vec::new();
        for asset in task.getattr("outlets")?.try_iter()? {
            let asset = asset?;
            let event = context
                .as_any()
                .get_item("outlet_events")?
                .get_item(&asset)?;
            let partitions = event
                .getattr("partition_keys")?
                .try_iter()?
                .map(|key| key?.extract::<String>())
                .collect::<PyResult<Vec<_>>>()?;
            events.push(dag_test::OutletEvent {
                name: asset.getattr("name")?.extract()?,
                uri: asset.getattr("uri")?.extract()?,
                extra: attr(py, "json", "dumps")?
                    .call1((event.getattr("extra")?,))?
                    .extract()?,
                partitions,
            });
        }
        if value.is_none() || !task.getattr("do_xcom_push")?.is_truthy()? {
            return Ok(InlineOutcome::Success(Vec::new(), events));
        }
        let mut outputs = Vec::new();
        if task.getattr("multiple_outputs")?.is_truthy()? {
            for (key, item) in value.cast::<PyDict>()?.iter() {
                outputs.push((key.extract::<String>()?, encode_xcom(&item)?));
            }
        }
        outputs.push(("return_value".to_owned(), encode_xcom(&value)?));
        Ok(InlineOutcome::Success(outputs, events))
    })();
    scope.call_method1("__exit__", (py.None(), py.None(), py.None()))?;
    match result {
        Err(e)
            if e.is_instance(
                py,
                &attr(py, "airflow.sdk.exceptions", "DownstreamTasksSkipped")?,
            ) =>
        {
            let targets = e.value(py).getattr("tasks")?;
            let targets = if targets.is_instance_of::<PyList>() {
                targets
            } else {
                PyList::new(py, [targets])?.into_any()
            };
            let mut tasks = Vec::new();
            for item in targets.try_iter()? {
                let item = item?;
                tasks.push(if item.is_instance_of::<PyString>() {
                    (item.extract()?, None)
                } else {
                    let (name, index) = item.extract::<(String, i64)>()?;
                    (name, Some(index))
                });
            }
            Ok(InlineOutcome::SkipDownstream(tasks))
        }
        Err(e)
            if e.is_instance(
                py,
                &attr(py, "airflow.sdk.exceptions", "AirflowSkipException")?,
            ) =>
        {
            Ok(InlineOutcome::Skipped)
        }
        Err(e)
            if e.is_instance_of::<pyo3::exceptions::PyException>(py)
                || e.is_instance(
                    py,
                    &attr(py, "airflow.sdk.exceptions", "AirflowTaskTimeout")?,
                ) =>
        {
            context.set_item("exception", e.value(py))?;
            let retry = !e.is_instance(
                py,
                &attr(py, "airflow.sdk.exceptions", "AirflowFailException")?,
            ) && can_retry;
            e.print(py);
            Ok(if retry {
                InlineOutcome::Retry
            } else {
                InlineOutcome::Failed
            })
        }
        other => other,
    }
}

fn execute_inline(
    database: &str,
    id: &str,
    dag: &Obj<'_>,
    run: &Obj<'_>,
    fields: &Bound<'_, PyDict>,
) -> PyResult<()> {
    use dag_test::InlineOutcome;
    let py = dag.py();
    let context = inline_context(database, dag, run, fields)?;
    let task = context.as_any().get_item("task")?;
    let ti = context.as_any().get_item("ti")?;
    let Some(outcome) = dag_test::run_inline(database, id, |can_retry| {
        run_operator(&task, &context, can_retry)
    })?
    else {
        return Ok(());
    };
    let (state, callback) = match &outcome {
        InlineOutcome::Success(..) | InlineOutcome::SkipDownstream(_) => {
            ("success", "on_success_callback")
        }
        InlineOutcome::Failed => ("failed", "on_failure_callback"),
        InlineOutcome::Retry => ("up_for_retry", "on_retry_callback"),
        InlineOutcome::Skipped => ("skipped", "on_skipped_callback"),
    };
    ti.setattr("state", state)?;
    callbacks(
        context.as_any().get_item("task")?.getattr(callback)?,
        &context,
    )?;
    Ok(())
}

pub(crate) fn execute_local_task(
    py: Python<'_>,
    database: &str,
    run: i64,
    id: &str,
) -> PyResult<()> {
    let Some((payload, path, bundle, revision)) = dag_test::local_workload(database, id)? else {
        return Ok(());
    };
    let fields = py
        .import("json")?
        .call_method1("loads", (payload,))?
        .cast_into::<PyDict>()?;
    let target: String = fields.as_any().get_item("dag_id")?.extract()?;
    let dag = crate::compat::local_dags::worker_dag(py, bundle, &revision, &path, &target)?;
    let view = run_view(py, database, run)?;
    execute_inline(database, id, &dag, view.bind(py), &fields)
}

struct TestRuntime<'a, 'py> {
    separate: bool,
    database: &'a str,
    run: i64,
    dag: &'a Obj<'py>,
    executor: &'a Obj<'py>,
    queue: &'a Obj<'py>,
    wait: &'a Obj<'py>,
    pattern: &'a Obj<'py>,
}

impl Runtime for TestRuntime<'_, '_> {
    type Failure = PyErr;
    fn expand_input(&self, id: &str) -> PyResult<Input> {
        let task = self.dag.call_method1("get_task", (id,))?;
        let input = if task.hasattr("_get_specified_expand_input")? {
            task.call_method0("_get_specified_expand_input")?
        } else {
            task.call_method0("get_closest_mapped_task_group")?
                .getattr("_expand_input")?
        };
        let value = input.getattr("value")?;

        if let Ok(d) = value.cast::<PyDict>() {
            Ok(Input::Product(
                d.iter()
                    .map(|(_, v)| mapping_input(&v))
                    .collect::<PyResult<_>>()?,
            ))
        } else {
            mapping_input(&value)
        }
    }

    fn retry_settings(&self, id: &str) -> PyResult<(f64, f64)> {
        let task = self.dag.call_method1("get_task", (id,))?;
        let delay = task
            .getattr("retry_delay")?
            .call_method0("total_seconds")?
            .extract::<f64>()?;
        let factor = task
            .getattr("retry_exponential_backoff")?
            .extract::<f64>()?;

        Ok((delay, factor))
    }

    fn backoff(&self, id: &str, logical: Option<String>) -> PyResult<Backoff> {
        let py = self.dag.py();
        let task = self.dag.call_method1("get_task", (id,))?;
        let cap = py
            .import("airflow.sdk.bases.operator")?
            .getattr("MAX_RETRY_DELAY")?
            .extract::<f64>()?;
        let date = datetime(py, logical.as_deref())?;

        let max = task.getattr("max_retry_delay")?;
        Ok(Backoff {
            cap,
            date: date.str()?.extract()?,
            dag_id: self.dag.getattr("dag_id")?.extract()?,
            maximum: if max.is_truthy()? {
                Some(max.call_method0("total_seconds")?.extract()?)
            } else {
                None
            },
        })
    }

    fn matches(&self, id: &str) -> PyResult<bool> {
        Ok(!self.pattern.is_none() && !self.pattern.call_method1("fullmatch", (id,))?.is_none())
    }

    fn dispatch(&self, payload: String, path: String, bundle: String) -> PyResult<()> {
        if self.queue.is_none() {
            let py = self.dag.py();
            let fields = py
                .import("json")?
                .call_method1("loads", (payload,))?
                .cast_into::<PyDict>()?;
            let id: String = fields.as_any().get_item("id")?.extract()?;
            if self.separate {
                let python = attr(py, "sys", "executable")?.extract::<std::path::PathBuf>()?;
                let database = self.database;
                let run = self.run;
                return Ok(py.detach(|| dag_test::run_worker(database, run, &id, &python))?);
            }
            let run = run_view(py, self.database, self.run)?;
            return execute_inline(self.database, &id, self.dag, run.bind(py), &fields);
        }
        self.queue.call1((self.executor, payload, path, bundle))?;
        Ok(())
    }

    fn heartbeat(&self) -> PyResult<Vec<String>> {
        self.executor.call_method0("heartbeat")?;
        let events = self.executor.call_method0("get_event_buffer")?;
        let mut finished = Vec::new();
        for (key, event) in events.cast::<PyDict>()?.iter() {
            let state: String = event.get_item(0)?.extract()?;
            if dag_test::worker_finished(&state) {
                finished.push(key.getattr("id")?.getattr("hex")?.extract()?);
            }
        }
        Ok(finished)
    }

    fn wait_for_worker(&self) -> PyResult<()> {
        self.wait.call1((self.executor,))?;
        Ok(())
    }

    fn wait_for_retry(&self, seconds: f64) -> PyResult<()> {
        self.dag
            .py()
            .import("threading")?
            .call_method0("Event")?
            .call_method1("wait", (seconds,))?;
        Ok(())
    }
}

#[pyfunction(signature=(database,id,method=None,kwargs=None))]
pub(crate) fn _queue_inline_task(
    database: &str,
    id: &str,
    method: Option<&str>,
    kwargs: Option<&str>,
) -> PyResult<()> {
    Ok(dag_test::queue_inline_task(database, id, method, kwargs)?)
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
    separate: bool,
) -> PyResult<Py<PyAny>> {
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
                teardown_fail_run: if task.getattr("is_teardown")?.is_truthy()? {
                    Some(task.getattr("on_failure_fail_dagrun")?.is_truthy()?)
                } else {
                    None
                },
                group: if group.is_none() {
                    None
                } else {
                    group.getattr("group_id")?.extract()?
                },
                mapped: task.call_method0("get_needs_expansion")?.is_truthy()?,
            },
        );
    }

    dag_test::run_tasks(
        database,
        run,
        graph,
        !executor.is_none(),
        &TestRuntime {
            separate,
            database,
            run,
            dag,
            executor,
            queue,
            wait,
            pattern,
        },
    )?;
    {
        let py = dag.py();
        let view = run_view(py, database, run)?;
        let success = view.bind(py).getattr("state")?.eq("success")?;
        let callback = dag.getattr(if success {
            "on_success_callback"
        } else {
            "on_failure_callback"
        })?;
        if callback.is_truthy()? {
            let instances =
                task_instances(py, database, run, Some(view.bind(py).getattr("state")?))?;
            let context = if let Some(instance) = instances.iter().next() {
                inline_context(
                    database,
                    dag,
                    view.bind(py),
                    instance.getattr("__dict__")?.cast::<PyDict>()?,
                )?
            } else {
                let context = PyDict::new(py);
                context.set_item("dag", dag)?;
                context.set_item("run_id", view.bind(py).getattr("run_id")?)?;
                context
            };
            context.set_item("reason", if success { "success" } else { "task_failure" })?;
            callbacks(callback, &context)?;
        }
        Ok(view)
    }
}

#[pyfunction]
fn config_value<'py>(
    py: Python<'py>,
    method: &str,
    section: &str,
    key: &str,
) -> PyResult<Obj<'py>> {
    attr(py, "airflow.sdk.configuration", "conf")?.call_method1(method, (section, key))
}

#[pyfunction]
pub(crate) fn _create_manual_run(
    database: &str,
    dag: &Obj<'_>,
    stored: (String, String),
    after: Obj<'_>,
    logical: Obj<'_>,
    conf: String,
) -> PyResult<i64> {
    let py = dag.py();
    let default = attr(py, MODULE_PATH, "_default_timezone")?;
    let now = py.import("pendulum")?.call_method1("now", ("UTC",))?;
    let after = if after.is_none() {
        now.clone()
    } else {
        utc_date(after, &default)?
    };
    let stamp = |date: &Obj<'_>| {
        date.call_method1("strftime", ("%Y-%m-%d %H:%M:%S.%f",))?
            .extract::<String>()
    };
    let logical = if logical.is_none() {
        None
    } else if logical.is(&attr(py, "airflow.sdk.definitions.param", "NOTSET")?) {
        Some(stamp(&now)?)
    } else {
        Some(stamp(&utc_date(logical, &default)?)?)
    };
    dag_test::ManualRun {
        dag: dag.getattr("dag_id")?.extract()?,
        tasks: dag
            .getattr("tasks")?
            .try_iter()?
            .map(|v| {
                let task = v?;
                Ok((
                    task.getattr("task_id")?.extract()?,
                    task.getattr("pool")?.extract()?,
                ))
            })
            .collect::<PyResult<_>>()?,
        hash: stored.0,
        bundle: stored.1,
        start: stamp(&now)?,
        logical,
        after: stamp(&after)?,
        suffix: after.call_method0("isoformat")?.extract()?,
        conf,
        user: py.import("getpass")?.call_method0("getuser")?.extract()?,
    }
    .create(
        database,
        |value| crate::compat::dag_snapshot::executor_config(py, value),
        |name, settings, logical| {
            let class = crate::compat::dag_snapshot::registered_timetable(py, name)?;
            let args = py
                .import("json")?
                .call_method1("loads", (settings.to_string(),))?;
            let tt = class.call_method1("deserialize", (args,))?;
            let kwargs = PyDict::new(py);
            kwargs.set_item(
                "run_after",
                py.import("pendulum")?.call_method1("parse", (logical,))?,
            )?;
            let interval = tt.call_method("infer_manual_data_interval", (), Some(&kwargs))?;
            Ok((
                stamp(&utc_date(interval.getattr("start")?, &default)?)?,
                stamp(&utc_date(interval.getattr("end")?, &default)?)?,
            ))
        },
    )
}
