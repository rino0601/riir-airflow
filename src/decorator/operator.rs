use super::*;
pub(super) fn group<'p>(dag: &Obj<'p>, group: Obj<'p>) -> PyResult<Obj<'p>> {
    if group.is_truthy()? {
        Ok(group)
    } else {
        sym(dag.py(), CTX, "TaskGroupContext")?.call_method1("get_current", (dag,))
    }
}

pub(super) fn keys(mut g: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = g.py();
    let keys =
        sym(py, "airflow.sdk.definitions.context", "KNOWN_CONTEXT_KEYS")?.call_method0("copy")?;
    while !g.is_none() {
        if g.is_instance(&sym(py, LOOP, "LoopTaskGroup")?)? {
            return keys.call_method1("union", (("loop",),));
        }
        g = g.getattr("parent_group")?;
    }
    Ok(keys)
}

fn core(id: &str) -> &str {
    match id.rsplit_once("__") {
        Some((base, n)) if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) => base,
        _ => id,
    }
}

#[pyfunction(signature=(task_id,dag=None,task_group=None))]
pub(super) fn get_unique_task_id(
    py: Python<'_>,
    task_id: String,
    dag: Option<Obj<'_>>,
    task_group: Option<Obj<'_>>,
) -> PyResult<String> {
    let dag = match dag {
        Some(d) => d,
        None => sym(py, CTX, "DagContext")?.call_method0("get_current")?,
    };
    if dag.is_none() {
        return Ok(task_id);
    }
    let g = group(&dag, task_group.unwrap_or_else(|| py.None().into_bound(py)))?;
    let id = if g.is_truthy()? {
        g.call_method1("child_id", (&task_id,))?.extract()?
    } else {
        task_id.clone()
    };
    let ids = dag.getattr("task_ids")?;
    if !ids.contains(&id)? {
        return Ok(task_id);
    }
    let prefix = format!("{}__", core(&id));
    let mut max = 0u64;
    for other in ids.try_iter()? {
        if let Some(n) = other?
            .extract::<String>()?
            .strip_prefix(&prefix)
            .and_then(|n| n.parse::<u64>().ok())
        {
            max = max.max(n);
        }
    }
    Ok(format!(
        "{}__{}",
        core(&task_id),
        max.checked_add(1)
            .ok_or_else(|| PyValueError::new_err("task id suffix overflow"))?
    ))
}

fn bind(
    f: &Obj<'_>,
    args: &Obj<'_>,
    kwargs: &Obj<'_>,
    ctx: &Obj<'_>,
    partial: bool,
) -> PyResult<()> {
    let py = f.py();
    let sig = signature(f)?;
    let params = PyList::empty(py);
    let mut required = Vec::new();
    let mut defaulted = false;
    for p in sig
        .getattr("parameters")?
        .call_method0("values")?
        .try_iter()?
    {
        let p = p?;
        let name = p.getattr("name")?.extract::<String>()?;
        let kind = p.getattr("kind")?;
        let positional = kind.lt(p.getattr("VAR_POSITIONAL")?)?;
        let default = p.getattr("default")?;
        let empty = default.is(&p.getattr("empty")?);
        if ctx.contains(&name)? {
            if name == "loop" && !kind.eq(p.getattr("KEYWORD_ONLY")?)? {
                return Err(PyValueError::new_err(
                    "The loop context parameter must be keyword-only",
                ));
            }
            if !empty && !default.is_none() {
                return Err(PyValueError::new_err(format!(
                    "Context key parameter {name} can't have a default other than None"
                )));
            }
        } else if positional && defaulted && empty {
            required.push(name);
        } else {
            defaulted |= positional && !empty;
            params.append(p)?;
            continue;
        }
        defaulted |= positional;
        params.append(p.call_method(
            "replace",
            (),
            Some(&[("default", py.None())].into_py_dict(py)?),
        )?)?;
    }
    let sig = sig.call_method(
        "replace",
        (),
        Some(&[("parameters", params)].into_py_dict(py)?),
    )?;
    let args = sym(py, "builtins", "tuple")?
        .call1((args,))?
        .cast_into::<PyTuple>()?;
    let kwargs = sym(py, "builtins", "dict")?
        .call1((kwargs,))?
        .cast_into::<PyDict>()?;
    let bound = match sig.call_method(
        if partial { "bind_partial" } else { "bind" },
        &args,
        Some(&kwargs),
    ) {
        Ok(b) => b,
        Err(e) => {
            if !args.is_empty()
                && e.to_string().contains("too many positional arguments")
                && f.hasattr("__code__")?
            {
                let mut frame = sym(py, "inspect", "currentframe")?.call0()?;
                while !frame.is_none() {
                    if frame.getattr("f_code")?.is(&f.getattr("__code__")?) {
                        return Err(PyTypeError::new_err(format!(
                            "{}. This can happen when a @task-decorated function shadows another callable and the decorated task object is called like a regular function. Rename the task function or call the original callable instead.",
                            e.value(py)
                        )));
                    }
                    frame = frame.getattr("f_back")?;
                }
            }
            return Err(e);
        }
    };
    if !partial {
        let provided = bound.getattr("arguments")?;
        let mut missing = Vec::new();
        for n in required {
            if !provided.contains(&n)? {
                missing.push(n)
            }
        }
        if !missing.is_empty() {
            missing.sort();
            return Err(PyTypeError::new_err(format!(
                "missing required argument(s): {}",
                missing.join(", ")
            )));
        }
    }
    Ok(())
}

pub(super) fn parent<'p>(s: &Obj<'p>, class: &str) -> PyResult<Obj<'p>> {
    sym(s.py(), "builtins", "super")?.call1((local(s.py(), class)?, s))
}

#[pyfunction(text_signature="(self, *, python_callable, task_id, op_args=None, op_kwargs=None, kwargs_to_upstream=None, **kwargs)",signature=(slf,*,python_callable,task_id,op_args=None,op_kwargs=None,kwargs_to_upstream=None,**kwargs))]
pub(super) fn init(
    slf: Obj<'_>,
    python_callable: Obj<'_>,
    mut task_id: String,
    op_args: Option<Obj<'_>>,
    op_kwargs: Option<Obj<'_>>,
    kwargs_to_upstream: Option<Dict<'_>>,
    kwargs: Option<Dict<'_>>,
) -> PyResult<()> {
    let py = slf.py();
    let opts = kwargs.unwrap_or_else(|| PyDict::new(py));
    let dag = get(&opts, "dag")?;
    let g = group(&dag, get(&opts, "task_group")?)?;
    if !slf.hasattr("_BaseOperator__from_mapped")?
        || !slf.getattr("_BaseOperator__from_mapped")?.is_truthy()?
    {
        task_id = get_unique_task_id(py, task_id, dag.extract()?, g.extract()?)?;
    }
    let args = op_args.unwrap_or_else(|| PyList::empty(py).into_any());
    let kw = op_kwargs.unwrap_or_else(|| PyDict::new(py).into_any());
    slf.setattr("python_callable", &python_callable)?;
    bind(
        &python_callable,
        &args,
        &kw,
        &keys(g)?,
        get(&opts, "_airflow_mapped_validation_only")?.is_truthy()?,
    )?;
    slf.setattr("op_args", args)?;
    slf.setattr("op_kwargs", kw)?;
    if let Some(extra) = kwargs_to_upstream {
        opts.call_method1("update", (extra,))?;
    }
    opts.set_item("task_id", task_id)?;
    parent(&slf, "DecoratedOperator")?.call_method("__init__", (), Some(&opts))?;
    Ok(())
}

#[pyfunction(signature=(s,/,*args,**kwargs))]
pub(super) fn defaults<'p>(
    s: Obj<'p>,
    args: Bound<'p, PyTuple>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<(Bound<'p, PyTuple>, Dict<'p>)> {
    let opts = kwargs.unwrap_or_else(|| PyDict::new(s.py()));
    if let Some(f) = opts.get_item("python_callable")? {
        let defaults = get(&opts, "default_args")?;
        let mut kw = get(&opts, "op_kwargs")?;
        if !kw.is_truthy()? {
            kw = PyDict::new(s.py()).into_any();
        }
        if defaults.is_truthy()? {
            for n in signature(&f)?.getattr("parameters")?.try_iter()? {
                let n = n?;
                if !kw.contains(&n)? && defaults.contains(&n)? {
                    kw.set_item(&n, defaults.get_item(&n)?)?;
                }
            }
        }
        opts.set_item("op_kwargs", kw)?;
    }
    Ok((args, opts))
}

#[pyfunction]
pub(super) fn asynchronous(s: Obj<'_>) -> PyResult<bool> {
    is_async_callable(s.getattr("python_callable")?)
}

#[pyfunction]
pub(super) fn execute<'p>(s: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = s.py();
    let asset = sym(py, "airflow.sdk.definitions.asset", "Asset")?;
    for a in sym(py, "itertools", "chain")?
        .call1((
            s.getattr("op_args")?,
            s.getattr("op_kwargs")?.call_method0("values")?,
        ))?
        .try_iter()?
    {
        let a = a?;
        if a.is_instance(&asset)? {
            s.getattr("inlets")?.call_method1("append", (a,))?;
        }
    }
    let out = parent(&s, "DecoratedOperator")?.call_method1("execute", (context,))?;
    s.call_method(
        "_handle_output",
        (),
        Some(&[("return_value", out)].into_py_dict(py)?),
    )
}

#[pyfunction]
pub(super) fn output<'p>(s: Obj<'p>, return_value: Obj<'p>) -> PyResult<Obj<'p>> {
    let asset = sym(s.py(), "airflow.sdk.definitions.asset", "Asset")?;
    let values = if return_value.is_instance_of::<PyList>() {
        return_value.clone()
    } else {
        PyTuple::new(s.py(), [&return_value])?.into_any()
    };
    for v in values.try_iter()? {
        let v = v?;
        if v.is_instance(&asset)? {
            s.getattr("outlets")?.call_method1("append", (v,))?;
        }
    }
    Ok(return_value)
}

#[pyfunction]
pub(super) fn context_kwargs<'p>(s: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    determine_kwargs(
        s.getattr("python_callable")?,
        s.getattr("op_args")?,
        context,
    )
}

#[pyfunction]
pub(super) fn source(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = s.py();
    let raw = sym(py, "inspect", "getsource")?
        .call1((s.getattr("python_callable")?,))?
        .extract::<String>()?;
    let lines = raw
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let text = sym(py, "textwrap", "dedent")?.call1((lines,))?;
    sym(
        py,
        "airflow.sdk.definitions._internal.decorators",
        "remove_task_decorator",
    )?
    .call1((format!("{text}\n"), s.getattr("custom_operator_name")?))
}
