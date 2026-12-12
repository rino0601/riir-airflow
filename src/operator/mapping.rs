use super::*;
use pyo3::types::PyList;

#[pyclass]
pub(super) struct Partial;

#[pymethods]
impl Partial {
    fn __get__<'p>(
        &self,
        py: Python<'p>,
        instance: Option<Obj<'p>>,
        owner: Option<Obj<'p>>,
    ) -> PyResult<Obj<'p>> {
        if instance.is_some() {
            return Ok(wrap_pyfunction!(reject_instance, py)?.into_any());
        }
        py.import("functools")?
            .call_method1("partial", (wrap_pyfunction!(partial, py)?, owner))
    }
}

#[pyfunction(signature=(**kwargs))]
fn reject_instance(kwargs: Option<Dict<'_>>) -> PyResult<()> {
    let _ = kwargs;
    Err(PyTypeError::new_err(
        "partial can only be called on Operator classes, not Tasks themselves",
    ))
}

// Explicit values take precedence over DAG defaults, then provider signature
// defaults and finally SDK defaults. Provider-only arguments wait for unmap.
fn fill_defaults<'p>(class: &Obj<'p>, options: &Dict<'p>, defaults: Obj<'p>) -> PyResult<()> {
    let py = class.py();
    let module = py.import(MODULE_PATH)?;
    let base = module.getattr("BaseOperator")?;
    let names = base
        .getattr("__init__")?
        .getattr("_BaseOperatorMeta__param_names")?;
    for (name, value) in defaults.cast::<PyDict>()?.iter() {
        if names.contains(&name)? {
            options.call_method1("setdefault", (name, value))?;
        }
    }
    let sdk = module.getattr("OPERATOR_DEFAULTS")?;
    let inspect = py.import("inspect")?;
    let empty = inspect.getattr("Parameter")?.getattr("empty")?;
    for item in class.call_method0("mro")?.try_iter()? {
        let provider = item?;
        if provider.is(&base) {
            break;
        }
        let init = provider
            .getattr("__dict__")?
            .call_method1("get", ("__init__",))?;
        if init.is_none() {
            continue;
        }
        let params = inspect
            .call_method1("signature", (provider.getattr("__init__")?,))?
            .getattr("parameters")?;
        for param in params.call_method0("values")?.try_iter()? {
            let param = param?;
            let name = param.getattr("name")?;
            let default = param.getattr("default")?;
            if sdk.contains(&name)? && !default.is(&empty) {
                options.call_method1("setdefault", (name, default))?;
            }
        }
    }
    for (name, value) in sdk.cast::<PyDict>()?.iter() {
        options.call_method1("setdefault", (name, value))?;
    }
    Ok(())
}

#[pyfunction(signature=(operator_class,/,*,task_id,dag=None,task_group=None,params=None,**kwargs))]
fn partial<'p>(
    operator_class: Obj<'p>,
    mut task_id: Obj<'p>,
    dag: Option<Obj<'p>>,
    task_group: Option<Obj<'p>>,
    params: Option<Obj<'p>>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<Obj<'p>> {
    let py = operator_class.py();
    let opts = kwargs.unwrap_or_else(|| PyDict::new(py));
    let mapping = py.import("airflow.sdk.definitions.mappedoperator")?;
    mapping.call_method1(
        "validate_mapping_kwargs",
        (&operator_class, "partial", &opts),
    )?;
    let (dag, group) = defaults::context(
        py,
        dag.unwrap_or_else(|| py.None().into_bound(py)),
        task_group.unwrap_or_else(|| py.None().into_bound(py)),
    )?;
    if group.is_truthy()? {
        task_id = group.call_method1("child_id", (task_id,))?;
    }
    let (defaults, params) = get_merged_defaults(
        dag.clone(),
        group.clone(),
        params.unwrap_or_else(|| py.None().into_bound(py)),
        opts.call_method1("pop", ("default_args", py.None()))?,
    )?;
    opts.set_item("task_id", &task_id)?;
    opts.set_item("dag", &dag)?;
    opts.set_item("task_group", group)?;
    fill_defaults(&operator_class, &opts, defaults)?;
    if opts.contains("task_concurrency")? {
        return Err(PyTypeError::new_err(
            "unexpected argument: task_concurrency",
        ));
    }
    for key in ["start_date", "end_date"] {
        if let Some(value) = opts.get_item(key)?
            && value.is_truthy()?
        {
            opts.set_item(
                key,
                py.import("airflow.sdk")?
                    .getattr("timezone")?
                    .call_method1("convert_to_utc", (value,))?,
            )?;
        }
    }
    if opts.as_any().get_item("pool_slots")?.lt(1)? {
        let suffix = if dag.is_truthy()? {
            format!(" in dag {}", dag.getattr("dag_id")?)
        } else {
            String::new()
        };
        return Err(PyValueError::new_err(format!(
            "pool slots for {task_id}{suffix} cannot be less than 1"
        )));
    }
    let base = py.import(MODULE_PATH)?.getattr("BaseOperator")?;
    for key in ["retries", "retry_delay", "max_retry_delay"] {
        let value = opts.call_method1("get", (key,))?;
        if key != "retries" || value.is_truthy()? {
            opts.set_item(key, base.call_method1(format!("_convert_{key}"), (value,))?)?;
        }
    }
    let collection = py.import("collections.abc")?.getattr("Collection")?;
    for kind in ["execute", "failure", "success", "retry", "skipped"] {
        let key = format!("on_{kind}_callback");
        let callback = opts.call_method1("get", (&key,))?;
        let callbacks = if !callback.is_truthy()? {
            PyList::empty(py).into_any()
        } else if callback.is_instance(&collection)? {
            py.import("builtins")?.getattr("list")?.call1((callback,))?
        } else {
            PyList::new(py, [callback])?.into_any()
        };
        opts.set_item(key, callbacks)?;
    }
    let args = PyDict::new(py);
    args.set_item("operator_class", operator_class)?;
    args.set_item("kwargs", opts)?;
    args.set_item("params", params)?;
    mapping.getattr("OperatorPartial")?.call((), Some(&args))
}
