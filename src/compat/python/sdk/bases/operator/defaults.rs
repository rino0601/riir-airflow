use super::*;
use pyo3::types::PyTuple;

#[pyfunction]
pub(super) fn get_merged_defaults<'p>(
    dag: Obj<'p>,
    task_group: Obj<'p>,
    task_params: Obj<'p>,
    task_default_args: Obj<'p>,
) -> PyResult<(Obj<'p>, Obj<'p>)> {
    let py = dag.py();
    let mapping = py.import("collections.abc")?.getattr("Mapping")?;
    let params_type = py
        .import("airflow.sdk.definitions.param")?
        .getattr("ParamsDict")?;
    let (args, params) = if dag.is_truthy()? {
        let copy = py.import("copy")?;
        let args = copy.call_method1("copy", (dag.getattr("default_args")?,))?;
        let params = copy.call_method1("deepcopy", (dag.getattr("params")?,))?;
        params.call_method1("_fill_missing_param_source", ("dag",))?;
        if task_group.is_truthy()? {
            let group = task_group.getattr("default_args")?;
            if group.is_truthy()? && !group.is_instance(&mapping)? {
                return Err(PyTypeError::new_err("default_args must be a mapping"));
            }
            args.call_method1("update", (group,))?;
        }
        (args, params)
    } else {
        (PyDict::new(py).into_any(), params_type.call0()?)
    };
    let merge = |values: &Obj<'p>| -> PyResult<()> {
        let task = params_type.call1((values,))?;
        task.call_method1("_fill_missing_param_source", ("task",))?;
        params.call_method1("update", (task,))?;
        Ok(())
    };
    if task_params.is_truthy()? {
        if !task_params.is_instance(&mapping)? {
            return Err(PyTypeError::new_err(format!(
                "params must be a mapping, got {}",
                task_params.get_type()
            )));
        }
        merge(&task_params)?;
    }
    if task_default_args.is_truthy()? {
        if !task_default_args.is_instance(&mapping)? {
            return Err(PyTypeError::new_err(format!(
                "default_args must be a mapping, got {}",
                task_params.get_type()
            )));
        }
        args.call_method1("update", (&task_default_args,))?;
        let nested = task_default_args.call_method1("get", ("params",))?;
        if nested.is_truthy()? {
            merge(&nested)?;
        }
    }
    Ok((args, params))
}

// Keep the signature and mapping metadata on one callable shared by class and instance access.
#[pyclass]
pub(super) struct Constructor(pub(super) Py<PyAny>);
#[pymethods]
impl Constructor {
    fn __get__<'p>(
        &self,
        py: Python<'p>,
        instance: Option<Obj<'p>>,
        _owner: Option<Obj<'p>>,
    ) -> PyResult<Obj<'p>> {
        match instance {
            Some(obj) => py
                .import("types")?
                .getattr("MethodType")?
                .call1((&self.0, obj)),
            None => Ok(self.0.bind(py).clone()),
        }
    }
}

#[pyfunction]
pub(super) fn apply_defaults(func: Obj<'_>) -> PyResult<Constructor> {
    let py = func.py();
    let params = py
        .import("inspect")?
        .call_method1("signature", (&func,))?
        .getattr("parameters")?;
    let mut names = vec![];
    let mut required = vec![];
    for item in params.call_method0("values")?.try_iter()? {
        let p = item?;
        let name = p.getattr("name")?.extract::<String>()?;
        let kind = p.getattr("kind")?;
        if name == "self"
            || kind.eq(p.getattr("VAR_POSITIONAL")?)?
            || kind.eq(p.getattr("VAR_KEYWORD")?)?
        {
            continue;
        }
        if name != "task_id" && p.getattr("default")?.is(&p.getattr("empty")?) {
            required.push(name.clone());
        }
        names.push(name);
    }
    required.sort();
    let functools = py.import("functools")?;
    let wrapper = functools.call_method1(
        "partial",
        (wrap_pyfunction!(construct, py)?, &func, &names, &required),
    )?;
    functools.call_method1("update_wrapper", (&wrapper, func))?;
    let set = py.import("builtins")?.getattr("set")?;
    wrapper.setattr("_BaseOperatorMeta__param_names", set.call1((names,))?)?;
    wrapper.setattr(
        "_BaseOperatorMeta__non_optional_args",
        set.call1((required,))?,
    )?;
    Ok(Constructor(wrapper.unbind()))
}

#[pyfunction(signature=(func,names,required,instance,/,*args,**kwargs))]
fn construct<'p>(
    func: Obj<'p>,
    names: Vec<String>,
    required: Vec<String>,
    instance: Obj<'p>,
    args: &Bound<'p, PyTuple>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<Obj<'p>> {
    let py = func.py();
    if !args.is_empty() {
        return Err(PyTypeError::new_err(
            "Use keyword arguments when initializing operators",
        ));
    }
    let mut kw = kwargs.unwrap_or_else(|| PyDict::new(py));

    let mapped = kw.call_method1(
        "pop",
        (
            "_airflow_from_mapped",
            py.import("builtins")?
                .call_method1("getattr", (&instance, "_BaseOperator__from_mapped", false))?,
        ),
    )?;
    let (dag, group) = context(
        py,
        kw.call_method1("get", ("dag",))?,
        kw.call_method1("get", ("task_group",))?,
    )?;
    if !dag.is_none() {
        kw.set_item("dag", &dag)?;
    }
    if !group.is_none() {
        kw.set_item("task_group", &group)?;
    }
    let (mut defaults, params) = get_merged_defaults(
        dag,
        group,
        kw.call_method1("pop", ("params", py.None()))?,
        kw.call_method1("pop", ("default_args", py.None()))?,
    )?;
    for name in names {
        if !kw.contains(&name)? && defaults.contains(&name)? {
            kw.set_item(&name, defaults.get_item(&name)?)?;
        }
    }
    let mut missing = vec![];
    for name in required {
        if !kw.contains(&name)? {
            missing.push(format!("'{name}'"));
        }
    }
    if !missing.is_empty() {
        return Err(PyTypeError::new_err(format!(
            "missing keyword argument{} {}",
            if missing.len() > 1 { "s" } else { "" },
            missing.join(", ")
        )));
    }
    if params.is_truthy()? {
        kw.set_item("params", params)?;
    }
    if instance.hasattr("_hook_apply_defaults")? {
        kw.set_item("default_args", &defaults)?;
        kw = instance
            .call_method("_hook_apply_defaults", (), Some(&kw))?
            .get_item(1)?
            .cast_into()?;
        defaults = kw.call_method1("pop", ("default_args", PyDict::new(py)))?;
    }
    let set = py
        .import("builtins")?
        .getattr("object")?
        .getattr("__setattr__")?;
    let init = "_BaseOperator__init_kwargs";
    if !instance.hasattr(init)? {
        set.call1((&instance, init, PyDict::new(py)))?;
    }
    set.call1((&instance, "_BaseOperator__from_mapped", &mapped))?;
    kw.set_item("default_args", defaults)?;
    let result = func.call((&instance,), Some(&kw))?;
    kw.del_item("default_args")?;
    instance.getattr(init)?.call_method1("update", (kw,))?;
    if instance.hasattr("_validate_start_from_trigger_kwargs")? {
        instance.call_method0("_validate_start_from_trigger_kwargs")?;
    }
    if !mapped.is_truthy()? && func.is(&instance.getattr("__init__")?.getattr("__wrapped__")?) {
        instance.call_method0("_set_xcomargs_dependencies")?;
        set.call1((&instance, "_BaseOperator__instantiated", true))?;
    }
    Ok(result)
}

pub(super) fn context<'p>(
    py: Python<'p>,
    mut dag: Obj<'p>,
    mut group: Obj<'p>,
) -> PyResult<(Obj<'p>, Obj<'p>)> {
    let context = py.import("airflow.sdk.definitions._internal.contextmanager")?;
    if dag.is_none() {
        dag = context.getattr("DagContext")?.call_method0("get_current")?;
    }
    if dag.is_truthy()? && !group.is_truthy()? {
        group = context
            .getattr("TaskGroupContext")?
            .call_method1("get_current", (&dag,))?;
    }
    Ok((dag, group))
}

const CALLBACKS: [&str; 5] = [
    "on_execute_callback",
    "on_failure_callback",
    "on_retry_callback",
    "on_success_callback",
    "on_skipped_callback",
];

pub(super) fn declare(
    m: &Bound<'_, PyModule>,
    shared: &Bound<'_, PyModule>,
    ns: &Dict<'_>,
) -> PyResult<()> {
    let py = m.py();
    let b = py.import("builtins")?;
    let mapping = PyDict::new(py);
    for key in [
        "owner",
        "email_on_failure",
        "email_on_retry",
        "ignore_first_depends_on_past",
        "pool_slots",
        "priority_weight",
        "queue",
        "retries",
        "retry_delay",
        "trigger_rule",
        "wait_for_past_depends_before_skipping",
        "weight_rule",
    ] {
        mapping.set_item(
            key,
            shared.getattr(format!("DEFAULT_{}", key.to_uppercase()))?,
        )?;
    }
    mapping.set_item(
        "execution_timeout",
        shared.getattr("DEFAULT_TASK_EXECUTION_TIMEOUT")?,
    )?;
    mapping.set_item("allow_nested_operators", true)?;
    mapping.set_item("retry_exponential_backoff", 0)?;
    mapping.set_item("executor_config", PyDict::new(py))?;
    for key in ["depends_on_past", "wait_for_downstream"] {
        mapping.set_item(key, false)?;
    }
    for key in ["map_index_template", "retry_policy"] {
        mapping.set_item(key, py.None())?;
    }
    for key in CALLBACKS.into_iter().chain(["inlets", "outlets"]) {
        mapping.set_item(key, pyo3::types::PyList::empty(py))?;
    }
    m.add("OPERATOR_DEFAULTS", &mapping)?;
    let fields = mapping.copy()?;
    for key in CALLBACKS.into_iter().chain([
        "inlets",
        "outlets",
        "executor_config",
        "email",
        "max_retry_delay",
        "start_date",
        "end_date",
        "dag",
        "params",
        "default_args",
        "pool",
        "sla",
        "pre_execute",
        "post_execute",
        "resources",
        "run_as_user",
        "max_active_tis_per_dag",
        "max_active_tis_per_dagrun",
        "executor",
        "task_group",
        "doc",
        "doc_md",
        "doc_json",
        "doc_yaml",
        "doc_rst",
        "task_display_name",
        "logger_name",
        "render_template_as_native_obj",
    ]) {
        fields.set_item(key, py.None())?;
    }
    fields.set_item("do_xcom_push", true)?;
    fields.set_item("multiple_outputs", false)?;
    let types = PyDict::new(py);
    for (ty, names) in [
        (
            "str",
            "task_id queue pool trigger_rule run_as_user map_index_template executor doc doc_md doc_json doc_yaml doc_rst task_display_name logger_name",
        ),
        (
            "bool",
            "email_on_retry email_on_failure depends_on_past ignore_first_depends_on_past wait_for_past_depends_before_skipping wait_for_downstream do_xcom_push multiple_outputs allow_nested_operators",
        ),
        (
            "int",
            "retries priority_weight pool_slots task_concurrency max_active_tis_per_dag max_active_tis_per_dagrun",
        ),
    ] {
        for name in names.split_whitespace() {
            types.set_item(name, b.getattr(ty)?)?;
        }
    }
    types.set_item(
        "email",
        (
            b.getattr("str")?,
            py.import("collections.abc")?.getattr("Sequence")?,
        ),
    )?;
    types.set_item(
        "retry_exponential_backoff",
        (b.getattr("int")?, b.getattr("float")?),
    )?;
    for key in ["start_date", "end_date"] {
        types.set_item(key, py.import("datetime")?.getattr("datetime")?)?;
    }
    m.add("BASEOPERATOR_ARGS_EXPECTED_TYPES", types)?;
    // Drive introspection, default merging and argument validation from the same field set.
    let inspect = py.import("inspect")?;
    let param = inspect.getattr("Parameter")?;
    let keyword = param.getattr("KEYWORD_ONLY")?;
    let mut params = vec![
        param.call1(("self", param.getattr("POSITIONAL_OR_KEYWORD")?))?,
        param.call1(("task_id", &keyword))?,
    ];
    // Only persist execution settings and graph metadata. Hooks and callbacks
    // are represented by their presence flags in serialized DAGs.
    let mut serialized = vec![
        "task_id",
        "task_type",
        "downstream_task_ids",
        "returns_dag_result",
        "template_fields",
        "template_ext",
        "template_fields_renderers",
        "ui_color",
        "ui_fgcolor",
        "is_setup",
        "is_teardown",
        "on_failure_fail_dagrun",
        "start_trigger_args",
        "start_from_trigger",
        "_needs_expansion",
        "has_retry_policy",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();
    for (key, value) in fields.iter() {
        let name = key.extract::<String>()?;
        if CALLBACKS.contains(&name.as_str()) {
            serialized.push(format!("has_{name}"));
        } else if !matches!(
            name.as_str(),
            "default_args" | "sla" | "dag" | "task_group" | "retry_policy"
        ) {
            serialized.push(attribute(&name).to_owned());
        }

        let opts = PyDict::new(py);
        opts.set_item("default", &value)?;
        params.push(param.call((key.clone(), &keyword), Some(&opts))?);
        if !matches!(
            key.extract::<String>()?.as_str(),
            "dag" | "task_display_name" | "pre_execute" | "post_execute"
        ) {
            ns.set_item(key, value)?;
        }
    }
    ns.set_item(
        "_BaseOperator__serialized_fields",
        b.call_method1("frozenset", (serialized,))?,
    )?;
    params.push(param.call1(("kwargs", param.getattr("VAR_KEYWORD")?))?);
    let init = py
        .import("functools")?
        .call_method1("partial", (wrap_pyfunction!(initialize, m)?, fields))?;
    init.setattr(
        "__signature__",
        inspect.call_method1("Signature", (params,))?,
    )?;
    init.setattr("__name__", "__init__")?;
    ns.set_item("__init__", init)?;
    ns.set_item("pool", shared.getattr("DEFAULT_POOL_NAME")?)?;
    Ok(())
}

#[pyfunction(signature=(fields,task,/,*,task_id,**kwargs))]
fn initialize<'p>(
    fields: Dict<'p>,
    task: Obj<'p>,
    mut task_id: Obj<'p>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<()> {
    let py = task.py();
    let kw = kwargs.unwrap_or_else(|| PyDict::new(py));
    kw.call_method1("pop", ("_airflow_mapped_validation_only", py.None()))?;
    for key in kw.keys().iter() {
        if !fields.contains(&key)? {
            return Err(PyTypeError::new_err(format!(
                "Invalid arguments were passed to {} (task_id: {task_id}). Invalid argument: {key}",
                task.get_type().name()?
            )));
        }
    }
    let values = fields.copy()?;
    values.call_method1("update", (kw,))?;
    let group = values.as_any().get_item("task_group")?;
    let mapped = task.getattr("_BaseOperator__from_mapped")?.is_truthy()?;
    if group.is_truthy()? && !mapped {
        task_id = group.call_method1("child_id", (task_id,))?;
    }
    task.setattr("task_id", &task_id)?;
    if group.is_truthy()? && !mapped {
        group.call_method1("add", (&task,))?;
    }
    let shared = py.import("airflow.sdk.definitions._internal.abstractoperator")?;
    shared
        .getattr("AbstractOperator")?
        .call_method1("__init__", (&task,))?;
    py.import("airflow.sdk.definitions._internal.node")?
        .call_method1("validate_key", (&task_id,))?;
    let sdk = py.import("airflow.sdk")?;
    let dag = values.call_method1("pop", ("dag",))?;
    for (key, mut value) in values.iter() {
        let name = key.extract::<String>()?;
        if matches!(name.as_str(), "default_args" | "sla") {
            continue;
        }
        let attr = attribute(&name);
        match attr {
            "params" => {
                value = py
                    .import("airflow.sdk.definitions.param")?
                    .call_method1("ParamsDict", (value,))?
            }
            "pool" if value.is_none() => value = shared.getattr("DEFAULT_POOL_NAME")?,
            "pool_slots" if value.lt(1)? => {
                return Err(PyValueError::new_err(format!(
                    "pool slots for {task_id} cannot be less than 1"
                )));
            }
            "executor_config" if !value.is_truthy()? => value = PyDict::new(py).into_any(),
            "execution_timeout"
                if !value.is_none()
                    && !value.is_instance(&py.import("datetime")?.getattr("timedelta")?)? =>
            {
                return Err(PyTypeError::new_err("execution_timeout must be timedelta"));
            }
            "start_date" | "end_date" => {
                value = sdk
                    .getattr("timezone")?
                    .call_method1("convert_to_utc", (value,))?
            }
            "trigger_rule" => value = sdk.call_method1("TriggerRule", (value,))?,
            "inlets" | "outlets" => value = collect(value)?,
            _ if CALLBACKS.contains(&attr) => value = collect(value)?,
            _ => {}
        }
        task.setattr(attr, value)?;
    }
    if task.getattr("wait_for_downstream")?.is_truthy()? {
        task.setattr("depends_on_past", true)?;
    }
    let templates = task.getattr("template_fields")?;
    if templates.is_instance_of::<pyo3::types::PyString>() {
        task.setattr("template_fields", vec![templates])?;
    }
    task.setattr("is_setup", false)?;
    task.setattr("is_teardown", false)?;
    let setup = py
        .import("airflow.sdk.definitions._internal.setup_teardown")?
        .getattr("SetupTeardownContext")?;
    if setup.getattr("active")?.is_truthy()? {
        setup.call_method1("update_context_map", (&task,))?;
    }
    if !dag.is_none() {
        task.setattr("dag", dag)?;
    }
    py.import("airflow.sdk.definitions._internal.types")?
        .call_method1(
            "validate_instance_args",
            (
                &task,
                py.import(MODULE_PATH)?
                    .getattr("BASEOPERATOR_ARGS_EXPECTED_TYPES")?,
            ),
        )?;
    let weight = task.getattr("priority_weight")?;
    if weight.gt(i32::MAX)? {
        task.setattr("priority_weight", i32::MAX)?;
    } else if weight.lt(i32::MIN)? {
        task.setattr("priority_weight", i32::MIN)?;
    }
    Ok(())
}

fn collect(value: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = value.py();
    if !value.is_truthy()? {
        return Ok(pyo3::types::PyList::empty(py).into_any());
    }
    if value.is_instance(&py.import("collections.abc")?.getattr("Collection")?)? {
        py.import("builtins")?.call_method1("list", (value,))
    } else {
        Ok(pyo3::types::PyList::new(py, [value])?.into_any())
    }
}

fn attribute(name: &str) -> &str {
    match name {
        "task_display_name" => "_task_display_name",
        "logger_name" => "_logger_name",
        "pre_execute" => "_pre_execute_hook",
        "post_execute" => "_post_execute_hook",
        other => other,
    }
}
