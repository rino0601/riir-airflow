use super::*;

#[pyfunction]
pub(super) fn validate_mapping_kwargs(op: Obj<'_>, func: &str, value: Dict<'_>) -> PyResult<()> {
    let unknown = value.copy()?;
    let py = op.py();
    let input = py.import(INPUT)?;
    for base in op.call_method0("mro")?.try_iter()? {
        let init = base?.getattr("__init__")?;
        if !init.hasattr("_BaseOperatorMeta__param_names")? {
            continue;
        }
        for name in init.getattr("_BaseOperatorMeta__param_names")?.try_iter()? {
            let name = name?;
            if let Some(v) = unknown.get_item(&name)? {
                unknown.del_item(&name)?;
                if func == "expand"
                    && !v.is(&sym(
                        py,
                        "airflow.sdk.definitions._internal.types",
                        "NOTSET",
                    )?)
                    && !input.call_method1("is_mappable", (&v,))?.is_truthy()?
                {
                    return Err(PyValueError::new_err(format!(
                        "{}.expand() got an unexpected type {} for keyword argument {name}",
                        op.getattr("__name__")?,
                        v.get_type().name()?.repr()?
                    )));
                }
            }
        }
        if unknown.is_empty() {
            return Ok(());
        }
    }
    let names = unknown
        .keys()
        .iter()
        .map(|k| Ok(k.repr()?.to_string()))
        .collect::<PyResult<Vec<_>>>()?;
    let msg = if names.len() == 1 {
        "an unexpected keyword argument"
    } else {
        "unexpected keyword arguments"
    };
    Err(PyTypeError::new_err(format!(
        "{}.{func}() got {msg} {}",
        op.getattr("__name__")?,
        names.join(", ")
    )))
}

#[pyfunction]
pub(super) fn is_mappable_value(value: Obj<'_>) -> PyResult<bool> {
    let py = value.py();
    Ok((value.is_instance_of::<PyDict>()
        || value.is_instance(&sym(py, "collections.abc", "Sequence")?)?)
        && !value.is_instance_of::<PyString>()
        && !value.is_instance_of::<PyBytes>()
        && !value.is_instance_of::<PyByteArray>())
}

#[pyfunction]
pub(super) fn _is_container(mut obj: Obj<'_>) -> PyResult<bool> {
    if let Ok(keys) = obj.cast::<super::super::variable::VariableKeys>() {
        obj = keys.get().resolve(obj.py())?;
    }
    Ok(!obj.is_instance_of::<PyString>() && obj.hasattr("__iter__")?)
}

#[pyfunction]
pub(super) fn ensure_xcomarg_return_value(arg: Obj<'_>) -> PyResult<()> {
    let py = arg.py();
    if arg.is_instance(&xcom(py)?)? {
        let expected = sym(py, "airflow.sdk.bases.xcom", "BaseXCom")?.getattr("XCOM_RETURN_KEY")?;
        for pair in arg.call_method0("iter_references")?.try_iter()? {
            let pair = pair?;
            let key = pair.get_item(1)?;
            if !key.eq(&expected)? {
                return Err(PyValueError::new_err(format!(
                    "cannot map over XCom with custom key {} from {}",
                    key.repr()?,
                    pair.get_item(0)?
                )));
            }
        }
    } else if _is_container(arg.clone())? {
        let values = if arg.is_instance(&sym(py, "collections.abc", "Mapping")?)? {
            arg.call_method0("values")?
        } else {
            arg
        };
        for v in values.try_iter()? {
            ensure_xcomarg_return_value(v?)?;
        }
    }
    Ok(())
}

#[pyfunction(signature=(kwargs1,kwargs2,*,fail_reason))]
pub(super) fn prevent_duplicates(
    kwargs1: Obj<'_>,
    kwargs2: Obj<'_>,
    fail_reason: &str,
) -> PyResult<()> {
    let mut keys = sym(kwargs1.py(), "builtins", "set")?
        .call1((kwargs1,))?
        .call_method1("intersection", (kwargs2,))?
        .try_iter()?
        .map(|k| k?.extract::<String>())
        .collect::<PyResult<Vec<_>>>()?;
    if keys.is_empty() {
        return Ok(());
    }
    keys.sort();
    let suffix = if keys.len() == 1 { "" } else { "s" };
    Err(PyTypeError::new_err(format!(
        "{fail_reason} argument{suffix}: {}",
        keys.join(", ")
    )))
}

#[pyfunction]
pub(super) fn validate_partial(s: Obj<'_>) -> PyResult<()> {
    validate_mapping_kwargs(
        s.getattr("operator_class")?,
        "partial",
        s.getattr("kwargs")?.cast_into()?,
    )
}
#[pyfunction]
pub(super) fn partial_repr(s: Obj<'_>) -> PyResult<String> {
    let args = s
        .getattr("kwargs")?
        .cast::<PyDict>()?
        .iter()
        .map(|(k, v)| Ok(format!("{k}={}", v.repr()?)))
        .collect::<PyResult<Vec<_>>>()?;
    Ok(format!(
        "{}.partial({})",
        s.getattr("operator_class")?.getattr("__name__")?,
        args.join(", ")
    ))
}
#[pyfunction]
pub(super) fn warn_unused(s: Obj<'_>) -> PyResult<()> {
    if s.hasattr("_expand_called")? && !s.getattr("_expand_called")?.is_truthy()? {
        let id = match s.getattr("kwargs")?.cast::<PyDict>()?.get_item("task_id")? {
            Some(id) => id.repr()?.to_string(),
            None => format!("at {:p}", s.as_ptr()),
        };
        s.py()
            .import("warnings")?
            .call_method1("warn", (format!("Task {id} was never mapped!"),))?;
    }
    Ok(())
}
#[pyfunction(signature=(s,/,**mapped_kwargs))]
pub(super) fn expand<'p>(s: Obj<'p>, mapped_kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let args = mapped_kwargs
        .filter(|v| !v.is_empty())
        .ok_or_else(|| PyTypeError::new_err("no arguments to expand against"))?;
    validate_mapping_kwargs(s.getattr("operator_class")?, "expand", args.clone())?;
    prevent_duplicates(s.getattr("kwargs")?, args.clone().into_any(), DUPLICATE)?;
    let input = sym(s.py(), INPUT, "DictOfListsExpandInput")?.call1((args,))?;
    build(s, input, false)
}
#[pyfunction(signature=(s,kwargs,*,strict=true))]
pub(super) fn expand_kwargs<'p>(s: Obj<'p>, kwargs: Obj<'p>, strict: bool) -> PyResult<Obj<'p>> {
    crate::compat::python::sdk::bases::decorator::validate_expand_kwargs(&kwargs)?;
    let input = sym(s.py(), INPUT, "ListOfDictsExpandInput")?.call1((kwargs,))?;
    build(s, input, strict)
}

#[pyfunction(signature=(s,expand_input,*,strict))]
pub(super) fn build<'p>(s: Obj<'p>, expand_input: Obj<'p>, strict: bool) -> PyResult<Obj<'p>> {
    let py = s.py();
    s.setattr("_expand_called", true)?;
    ensure_xcomarg_return_value(expand_input.getattr("value")?)?;
    let class = s.getattr("operator_class")?;
    let opts = s.getattr("kwargs")?.cast_into::<PyDict>()?.copy()?;
    let args = PyDict::new(py);
    for k in IDENTITY {
        args.set_item(k, opts.call_method1("pop", (k, py.None()))?)?;
    }
    for k in [
        "operator_extra_links",
        "template_ext",
        "template_fields",
        "template_fields_renderers",
        "ui_color",
        "ui_fgcolor",
        "is_stub",
    ] {
        args.set_item(k, class.getattr(k)?)?;
    }
    for (k, module, name) in [
        (
            "is_empty",
            "airflow.providers.standard.operators.empty",
            "EmptyOperator",
        ),
        ("is_sensor", "airflow.sdk", "BaseSensorOperator"),
        (
            "can_skip_downstream",
            "airflow.sdk.bases.skipmixin",
            "SkipMixin",
        ),
    ] {
        args.set_item(
            k,
            sym(py, "builtins", "issubclass")?.call1((&class, sym(py, module, name)?))?,
        )?;
    }
    let getattr = sym(py, "builtins", "getattr")?;
    for (k, default) in [
        ("start_trigger_args", py.None()),
        (
            "start_from_trigger",
            false.into_pyobject(py)?.to_owned().into_any().unbind(),
        ),
    ] {
        args.set_item(
            k,
            match opts.get_item(k)? {
                Some(v) => v,
                None => getattr.call1((&class, k, default))?,
            },
        )?;
    }
    args.set_item("task_module", class.getattr("__module__")?)?;
    args.set_item("task_type", class.getattr("__name__")?)?;
    args.set_item(
        "operator_name",
        getattr.call1((&class, "custom_operator_name", class.getattr("__name__")?))?,
    )?;
    args.set_item("params", s.getattr("params")?)?;
    args.set_item("operator_class", class)?;
    args.set_item("partial_kwargs", opts)?;
    args.set_item("expand_input", expand_input)?;
    args.set_item("expand_input_attr", "expand_input")?;
    args.set_item("disallow_kwargs_override", strict)?;
    sym(py, MODULE_PATH, "MappedOperator")?.call((), Some(&args))
}
