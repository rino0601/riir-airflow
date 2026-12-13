use super::*;

#[pyfunction(signature=(dag_id_or_func=None,__DAG_class=None,__warnings_stacklevel_delta=2,**decorator_kwargs))]
#[allow(non_snake_case)]
pub(super) fn dag<'p>(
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
pub(super) fn param<'p>(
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
pub(super) fn valid_result(value: &Obj<'_>) -> PyResult<bool> {
    Ok(value.is_instance(&attr(
        value.py(),
        "airflow.sdk.definitions.xcom_arg",
        "PlainXComArg",
    )?)? && value.getattr("key")?.eq("return_value")?)
}
#[pyfunction]
pub(super) fn add_result<'p>(_dag: Obj<'p>, xcom_arg: Obj<'p>) -> PyResult<Obj<'p>> {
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
