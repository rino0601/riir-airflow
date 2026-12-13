use super::*;

pub(super) fn fields<'p>(m: &Bound<'p, PyModule>) -> PyResult<Bound<'p, PyDict>> {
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
pub(super) fn fileloc(py: Python<'_>) -> PyResult<Obj<'_>> {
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
            let ty = attr(py, "airflow.sdk.api.datamodels._generated", "DagRunType")?;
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
pub(super) fn _create_timetable<'p>(interval: Obj<'p>, timezone: Obj<'p>) -> PyResult<Obj<'p>> {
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
    } else if interval.is_instance(&attr(py, "datetime", "timedelta")?)?
        || interval.is_instance(&attr(py, "dateutil.relativedelta", "relativedelta")?)?
    {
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
            if !v.contains(
                attr(py, "airflow.sdk.api.datamodels._generated", "DagRunType")?.getattr(kind)?,
            )? {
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
pub(super) fn __attrs_post_init__(dag: Obj<'_>) -> PyResult<()> {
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
pub(super) fn validate(dag: Obj<'_>) -> PyResult<()> {
    dag.getattr("timetable")?.call_method0("validate")?;
    dag.call_method0("validate_setup_teardown")?;
    attr(dag.py(), LOOP, "check_expansions_over_loop_tasks")?.call1((&dag,))?;
    owner_links(&dag.getattr("owner_links")?)
}
#[pyfunction]
pub(super) fn validate_setup_teardown(dag: Obj<'_>) -> PyResult<()> {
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
