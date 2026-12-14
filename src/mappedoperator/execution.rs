use super::*;

#[pyfunction]
pub(super) fn attach(s: Obj<'_>) -> PyResult<()> {
    if !s.call_method0("get_closest_mapped_task_group")?.is_none() {
        return Err(pyo3::exceptions::PyNotImplementedError::new_err(
            "operator expansion in an expanded task group is not yet supported",
        ));
    }
    for (k, method) in [("task_group", "add"), ("dag", "add_task")] {
        let parent = s.getattr(k)?;
        if parent.is_truthy()? {
            parent.call_method1(method, (&s,))?;
        }
    }
    let apply = xcom(s.py())?.getattr("apply_upstream_relationship")?;
    apply.call1((&s, input(s.clone())?.getattr("value")?))?;
    let fields = s.getattr("template_fields")?;
    for (k, v) in s.getattr("partial_kwargs")?.cast::<PyDict>()?.iter() {
        if fields.contains(k)? {
            apply.call1((&s, v))?;
        }
    }
    Ok(())
}

#[pyfunction]
pub(super) fn input(s: Obj<'_>) -> PyResult<Obj<'_>> {
    s.getattr(s.getattr("_expand_input_attr")?.cast::<PyString>()?)
}
#[pyfunction]
pub(super) fn dependencies(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = s.py();
    let refs = xcom(py)?.call_method1("iter_xcom_references", (input(s)?,))?;
    sym(py, "builtins", "map")?.call1((sym(py, "operator", "itemgetter")?.call1((0,))?, refs))
}
#[pyfunction]
pub(super) fn resolve<'p>(s: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    input(s)?.call_method1("resolve", (context,))
}

#[pyfunction(signature=(s,mapped_kwargs,*,strict))]
pub(super) fn merge<'p>(s: Obj<'p>, mapped_kwargs: Obj<'p>, strict: bool) -> PyResult<Dict<'p>> {
    let partial = s.getattr("partial_kwargs")?;
    if strict {
        prevent_duplicates(partial.clone(), mapped_kwargs.clone(), DUPLICATE)?;
    }
    let args = PyDict::new(s.py());
    for k in IDENTITY {
        args.set_item(k, s.getattr(k)?)?;
    }
    args.call_method1("update", (partial,))?;
    args.call_method1("update", (&mapped_kwargs,))?;
    let params = sym(s.py(), "copy", "copy")?.call1((s.getattr("params")?,))?;
    if mapped_kwargs.contains("params")? {
        params.call_method1("update", (mapped_kwargs.get_item("params")?,))?;
    }
    args.set_item("params", params)?;
    Ok(args)
}

#[pyfunction]
pub(super) fn unmap<'p>(s: Obj<'p>, resolve: Obj<'p>) -> PyResult<Obj<'p>> {
    // TaskFlow owns the split between callable and operator arguments.
    let flags = [("strict", s.getattr("_disallow_kwargs_override")?)].into_py_dict(s.py())?;
    let args = s
        .call_method("_get_unmap_kwargs", (resolve,), Some(&flags))?
        .cast_into::<PyDict>()?;
    let attrs = PyDict::new(s.py());
    for k in ["is_setup", "is_teardown", "on_failure_fail_dagrun"] {
        attrs.set_item(k, args.call_method1("pop", (k, false))?)?;
    }
    args.set_item("task_id", s.getattr("task_id")?)?;
    args.set_item("_airflow_from_mapped", true)?;
    let op = s.getattr("operator_class")?.call((), Some(&args))?;
    for (key, v) in attrs.iter() {
        op.setattr(key.cast::<PyString>()?, v)?;
    }
    for k in [
        "returns_dag_result",
        "downstream_task_ids",
        "upstream_task_ids",
    ] {
        op.setattr(k, s.getattr(k)?)?;
    }
    Ok(op)
}

#[pyfunction(signature=(s,context,jinja_env=None))]
pub(super) fn render<'p>(s: Obj<'p>, context: Obj<'p>, jinja_env: Option<Obj<'p>>) -> PyResult<()> {
    let py = s.py();
    let env = match jinja_env {
        Some(e) if e.is_truthy()? => e,
        _ => s.call_method0("get_template_env")?,
    };
    let resolved = s.call_method1("_expand_mapped_kwargs", (&context,))?;
    let task = s.call_method1("unmap", (resolved.get_item(0)?,))?;
    sym(
        py,
        "airflow.sdk.execution_time.context",
        "context_update_for_unmapped",
    )?
    .call1((&context, &task))?;
    let args = [
        ("parent", task.clone()),
        ("template_fields", s.getattr("template_fields")?),
        ("context", context),
        ("jinja_env", env),
        ("seen_oids", resolved.get_item(1)?),
    ]
    .into_py_dict(py)?;
    task.call_method("_do_render_template_fields", (), Some(&args))?;
    Ok(())
}

#[pyfunction(signature=(s,*,context))]
pub(super) fn trigger<'p>(s: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = s.py();
    let base = s.getattr("start_trigger_args")?;
    if !base.is_truthy()? {
        return Ok(py.None().into_bound(py));
    }
    let mapped = s
        .call_method1("_expand_mapped_kwargs", (context,))?
        .get_item(0)?;
    let partial = s.getattr("partial_kwargs")?;
    if s.getattr("_disallow_kwargs_override")?.is_truthy()? {
        prevent_duplicates(partial.clone(), mapped.clone(), DUPLICATE)?;
    }
    let args = PyDict::new(py);
    for k in ["trigger_cls", "next_method"] {
        args.set_item(k, base.getattr(k)?)?;
    }
    for (key, attr) in [
        ("trigger_kwargs", "trigger_kwargs"),
        ("next_kwargs", "next_kwargs"),
        ("trigger_timeout", "timeout"),
    ] {
        let default = partial.call_method1("get", (key, base.getattr(attr)?))?;
        args.set_item(attr, mapped.call_method1("get", (key, default))?)?;
    }
    sym(py, "airflow.triggers.base", "StartTriggerArgs")?.call((), Some(&args))
}
