use super::*;
#[pyfunction]
pub(super) fn function_signature(s: Obj<'_>) -> PyResult<Obj<'_>> {
    signature(&s.getattr("function")?)
}

#[pyfunction]
pub(super) fn names(s: Obj<'_>) -> PyResult<Obj<'_>> {
    sym(s.py(), "builtins", "set")?
        .call1((s.getattr("function_signature")?.getattr("parameters")?,))
}

#[pyfunction]
pub(super) fn validate(s: Obj<'_>, func: &str, kwargs: Dict<'_>) -> PyResult<()> {
    let py = s.py();
    if is_decorated_task(s.clone())? {
        let opts = options(&s)?;
        let ctx = keys(group(&get(&opts, "dag")?, get(&opts, "task_group")?)?)?;
        let reserved = ctx.call_method1("intersection", (&kwargs,))?;
        if !reserved.is_empty()? {
            let mut names = Vec::new();
            for n in reserved.try_iter()? {
                names.push(format!("'{}'", n?));
            }
            return Err(PyValueError::new_err(format!(
                "cannot call {func}() on task context variable{} {}",
                if names.len() > 1 { "s" } else { "" },
                names.join(", ")
            )));
        }
    }
    let params = s.getattr("function_signature")?.getattr("parameters")?;
    for p in params.call_method0("values")?.try_iter()? {
        let p = p?;
        if p.getattr("kind")?.eq(p.getattr("VAR_KEYWORD")?)? {
            return Ok(());
        }
    }
    let mut unknown = Vec::new();
    for (k, v) in kwargs.iter() {
        if !params.contains(&k)? {
            unknown.push(format!("'{k}'"));
        } else if func == "expand" && !sym(py, INPUT, "is_mappable")?.call1((&v,))?.is_truthy()? {
            return Err(PyValueError::new_err(format!(
                "expand() got an unexpected type '{}' for keyword argument '{k}'",
                v.get_type().name()?
            )));
        }
    }
    if !unknown.is_empty() {
        return Err(PyTypeError::new_err(format!(
            "{func}() got {} {}",
            if unknown.len() == 1 {
                "an unexpected keyword argument"
            } else {
                "unexpected keyword arguments"
            },
            unknown.join(", ")
        )));
    }
    Ok(())
}

fn distinct(a: &Obj<'_>, b: &Obj<'_>, reason: &str) -> PyResult<()> {
    sym(a.py(), MAP, "prevent_duplicates")?.call(
        (a, b),
        Some(&[("fail_reason", reason)].into_py_dict(a.py())?),
    )?;
    Ok(())
}

fn evolve<'p>(s: Obj<'p>, opts: Dict<'p>) -> PyResult<Obj<'p>> {
    let py = s.py();
    sym(py, "attr", "evolve")?.call((s,), Some(&[("kwargs", opts)].into_py_dict(py)?))
}

#[pyfunction(signature=(s,/,**kwargs))]
pub(super) fn partial<'p>(s: Obj<'p>, kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let kw = kwargs.unwrap_or_else(|| PyDict::new(s.py()));
    validate(s.clone(), "partial", kw.clone())?;
    let opts = options(&s)?;
    if let Some(old) = opts.get_item("op_kwargs")? {
        distinct(&old, &kw, "duplicate partial")?;
        kw.call_method1("update", (old,))?;
    }
    opts.set_item("op_kwargs", kw)?;
    evolve(s, opts)
}

#[pyfunction(signature=(s,/,**kwargs))]
pub(super) fn override_task<'p>(s: Obj<'p>, kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let opts = options(&s)?;
    if let Some(kw) = kwargs {
        opts.call_method1("update", (kw,))?;
    }
    evolve(s, opts)
}

fn check_trigger(s: &Obj<'_>, values: &Obj<'_>, method: &str) -> PyResult<()> {
    if !get(&s.getattr("kwargs")?, "trigger_rule")?.eq(sym(
        s.py(),
        "airflow.sdk",
        "TriggerRule",
    )?
    .getattr("ALWAYS")?)?
    {
        return Ok(());
    }
    let references =
        sym(s.py(), XCOM, "XComArg")?.call_method1("iter_xcom_references", (values,))?;
    if references.try_iter()?.next().transpose()?.is_some() {
        return Err(PyValueError::new_err(format!(
            "Task-generated mapping within a task using '{method}' is not allowed with trigger rule 'always'."
        )));
    }
    Ok(())
}

#[pyfunction(signature=(s,/,**map_kwargs))]
pub(super) fn expand<'p>(s: Obj<'p>, map_kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let py = s.py();
    let kw = map_kwargs.unwrap_or_else(|| PyDict::new(py));
    if kw.is_empty() {
        return Err(PyTypeError::new_err("no arguments to expand against"));
    }
    check_trigger(&s, &kw, "expand")?;
    validate(s.clone(), "expand", kw.clone())?;
    let opts = options(&s)?;
    if let Some(bound) = opts.get_item("op_kwargs")? {
        distinct(&bound, &kw, "mapping already partial")?;
    }
    mapped(
        &s,
        opts,
        sym(py, INPUT, "DictOfListsExpandInput")?.call1((kw,))?,
        false,
    )
}

pub(crate) fn validate_expand_kwargs(kwargs: &Obj<'_>) -> PyResult<()> {
    let py = kwargs.py();
    let xcom = sym(py, XCOM, "XComArg")?;
    let type_name = kwargs.get_type().name()?;
    let invalid =
        || PyTypeError::new_err(format!("expected XComArg or list[dict], not {type_name}"));
    if !kwargs.is_instance(&xcom)? {
        if !kwargs.is_instance(&sym(py, "collections.abc", "Sequence")?)? {
            return Err(invalid());
        }
        for row in kwargs.try_iter()? {
            let row = row?;
            if !row.is_instance(&xcom)? {
                if !row.is_instance(&sym(py, "collections.abc", "Mapping")?)? {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}

#[pyfunction(signature=(s,kwargs,*,strict=true))]
pub(super) fn expand_kwargs<'p>(s: Obj<'p>, kwargs: Obj<'p>, strict: bool) -> PyResult<Obj<'p>> {
    let py = s.py();
    validate_expand_kwargs(&kwargs)?;
    check_trigger(&s, &kwargs, "expand_kwargs")?;
    mapped(
        &s,
        options(&s)?,
        sym(py, INPUT, "ListOfDictsExpandInput")?.call1((kwargs,))?,
        strict,
    )
}

fn pop<'p>(d: &Dict<'p>, key: &str) -> PyResult<Obj<'p>> {
    d.call_method1("pop", (key, d.py().None()))
}

fn mapped<'p>(s: &Obj<'p>, opts: Dict<'p>, input: Obj<'p>, strict: bool) -> PyResult<Obj<'p>> {
    teardown(s, &opts)?;
    let py = s.py();
    sym(py, MAP, "ensure_xcomarg_return_value")?.call1((input.getattr("value")?,))?;
    let mut dag = pop(&opts, "dag")?;
    if !dag.is_truthy()? {
        dag = sym(py, CTX, "DagContext")?.call_method0("get_current")?;
    }
    let g = group(&dag, pop(&opts, "task_group")?)?;
    let args = PyDict::new(py);
    args.set_item("dag", &dag)?;
    args.set_item("task_group", &g)?;
    let merge = args.copy()?;
    merge.set_item("task_params", pop(&opts, "params")?)?;
    merge.set_item("task_default_args", pop(&opts, "default_args")?)?;
    let defaults = sym(py, OP, "get_merged_defaults")?.call((), Some(&merge))?;
    args.set_item("params", defaults.get_item(1)?)?;
    // Only BaseOperator parameters may flow from DAG defaults into mapped tasks.
    let partial = PyDict::new(py);
    for k in ["is_setup", "is_teardown", "on_failure_fail_dagrun"] {
        partial.set_item(k, s.getattr(k)?)?;
    }
    let params = signature(&sym(py, OP, "BaseOperator")?)?.getattr("parameters")?;
    for (k, v) in defaults.get_item(0)?.cast::<PyDict>()?.iter() {
        if params.contains(&k)?
            && !matches!(
                k.extract::<String>()?.as_str(),
                "default_args"
                    | "kwargs"
                    | "do_xcom_push"
                    | "multiple_outputs"
                    | "params"
                    | "task_concurrency"
            )
        {
            partial.set_item(k, v)?;
        }
    }
    partial.call_method1("update", (opts,))?;
    let mut id = get_unique_task_id(
        py,
        pop(&partial, "task_id")?.extract()?,
        dag.extract()?,
        g.extract()?,
    )?;
    if g.is_truthy()? {
        id = g.call_method1("child_id", (id,))?.extract()?;
    }
    args.set_item("task_id", &id)?;
    if get(&partial, "wait_for_downstream")?.is_truthy()? {
        partial.set_item("depends_on_past", true)?;
    }
    for k in ["start_date", "end_date"] {
        args.set_item(
            k,
            sym(py, "airflow.sdk", "timezone")?
                .call_method1("convert_to_utc", (pop(&partial, k)?,))?,
        )?;
    }
    if let Some(n) = partial.get_item("pool_slots")?
        && n.lt(1)?
    {
        return Err(PyValueError::new_err(format!(
            "pool slots for {id} cannot be less than 1"
        )));
    }
    for (k, convert) in [
        ("retries", "parse_retries"),
        ("retry_delay", "coerce_timedelta"),
        ("max_retry_delay", "coerce_timedelta"),
        ("resources", "coerce_resources"),
    ] {
        if let Some(v) = partial.get_item(k)?
            && !v.is(&sym(
                py,
                "airflow.sdk.definitions._internal.types",
                "NOTSET",
            )?)
        {
            partial.set_item(k, sym(py, OP, convert)?.call1((v,))?)?;
        }
    }
    for k in ["executor_config", "op_kwargs"] {
        partial.call_method1("setdefault", (k, PyDict::new(py)))?;
    }
    partial.call_method1("setdefault", ("op_args", PyList::empty(py)))?;
    let cls = s.getattr("operator_class")?;
    for k in [
        "operator_extra_links",
        "template_ext",
        "template_fields",
        "template_fields_renderers",
        "ui_color",
        "ui_fgcolor",
        "is_stub",
        "start_trigger_args",
        "start_from_trigger",
    ] {
        args.set_item(k, cls.getattr(k)?)?;
    }
    for (k, src) in [
        ("is_sensor", "_is_sensor"),
        ("can_skip_downstream", "_can_skip_downstream"),
        ("task_module", "__module__"),
        ("task_type", "__name__"),
    ] {
        args.set_item(k, cls.getattr(src)?)?;
    }
    args.set_item(
        "operator_name",
        cls.getattr("custom_operator_name")
            .or_else(|_| cls.getattr("__name__"))?,
    )?;
    args.set_item("operator_class", cls)?;
    args.set_item("partial_kwargs", partial)?;
    // TaskFlow expands function arguments, leaving classic operator expansion empty.
    args.set_item("expand_input", sym(py, INPUT, "EXPAND_INPUT_EMPTY")?)?;
    args.set_item("is_empty", false)?;
    args.set_item("multiple_outputs", s.getattr("multiple_outputs")?)?;
    args.set_item("python_callable", s.getattr("function")?)?;
    args.set_item("op_kwargs_expand_input", input)?;
    args.set_item("expand_input_attr", "op_kwargs_expand_input")?;
    args.set_item("disallow_kwargs_override", strict)?;
    args.set_item("returns_dag_result", s.getattr("returns_dag_result")?)?;
    result(
        s,
        local(py, "DecoratedMappedOperator")?.call((), Some(&args))?,
    )
}

#[pyfunction]
pub(super) fn resolve<'p>(s: Obj<'p>, context: Obj<'p>) -> PyResult<(Dict<'p>, Obj<'p>)> {
    if !s
        .getattr("expand_input")?
        .is(&sym(s.py(), INPUT, "EXPAND_INPUT_EMPTY")?)
    {
        return Err(pyo3::exceptions::PyAssertionError::new_err(
            "unexpected expand_input",
        ));
    }
    let data =
        parent(&s, "DecoratedMappedOperator")?.call_method1("_expand_mapped_kwargs", (context,))?;
    Ok((
        [("op_kwargs", data.get_item(0)?)].into_py_dict(s.py())?,
        data.get_item(1)?,
    ))
}

#[pyfunction(signature=(s,mapped_kwargs,*,strict))]
pub(super) fn unmap<'p>(s: Obj<'p>, mapped_kwargs: Obj<'p>, strict: bool) -> PyResult<Obj<'p>> {
    let old = s.getattr("partial_kwargs")?.get_item("op_kwargs")?;
    let new = mapped_kwargs.get_item("op_kwargs")?;
    if strict {
        distinct(&old, &new, "mapping already partial")?;
    }
    let merged = sym(s.py(), "builtins", "dict")?.call1((old,))?;
    merged.call_method1("update", (new,))?;
    let kw = [
        ("op_kwargs", merged),
        ("python_callable", s.getattr("python_callable")?),
        ("multiple_outputs", s.getattr("multiple_outputs")?),
    ]
    .into_py_dict(s.py())?;
    parent(&s, "DecoratedMappedOperator")?.call_method(
        "_get_unmap_kwargs",
        (kw,),
        Some(&[("strict", false)].into_py_dict(s.py())?),
    )
}
