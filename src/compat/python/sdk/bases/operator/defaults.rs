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
pub(super) struct Constructor(Py<PyAny>);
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
