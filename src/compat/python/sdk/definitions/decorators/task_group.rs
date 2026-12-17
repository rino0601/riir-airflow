use pyo3::{
    exceptions::PyTypeError,
    prelude::*,
    types::{IntoPyDict, PyDict, PyTuple},
};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.decorators.task_group";
const GROUP: &str = "airflow.sdk.definitions.taskgroup";
const INPUT: &str = "airflow.sdk.definitions._internal.expandinput";
const MAP: &str = "airflow.sdk.definitions.mappedoperator";
type Obj<'p> = Bound<'p, PyAny>;
type Dict<'p> = Bound<'p, PyDict>;

#[pyfunction(signature=(python_callable=None, **tg_kwargs))]
fn task_group<'p>(
    py: Python<'p>,
    python_callable: Option<Obj<'p>>,
    tg_kwargs: Option<Dict<'p>>,
) -> PyResult<Obj<'p>> {
    let factory = py.import(MODULE_PATH)?.getattr("_TaskGroupFactory")?;
    let options = tg_kwargs.unwrap_or_else(|| PyDict::new(py));
    if let Some(f) = python_callable
        && f.is_callable()
        && options.is_empty()
    {
        return factory.call1((f,));
    }
    py.import("functools")?.call_method(
        "partial",
        (factory,),
        Some(&[("tg_kwargs", options)].into_py_dict(py)?),
    )
}

#[pyfunction]
fn post_init(factory: Obj<'_>) -> PyResult<()> {
    let py = factory.py();
    let options = factory.getattr("tg_kwargs")?.cast_into::<PyDict>()?;
    py.import("inspect")?
        .call_method1(
            "signature",
            (factory.getattr("tg_class")?.getattr("__init__")?,),
        )?
        .call_method("bind_partial", (), Some(&options))?;
    options.call_method1(
        "setdefault",
        (
            "group_id",
            factory.getattr("function")?.getattr("__name__")?,
        ),
    )?;
    Ok(())
}

#[pyfunction]
fn finalize(factory: Obj<'_>) -> PyResult<()> {
    if factory.hasattr("partial_kwargs")?
        && factory.getattr("partial_kwargs")?.is_truthy()?
        && !factory.getattr("_task_group_created")?.is_truthy()?
    {
        let options = factory.getattr("tg_kwargs")?;
        let id = if options.contains("group_id")? {
            options.get_item("group_id")?.repr()?.to_string()
        } else {
            format!("at {:p}", factory.as_ptr())
        };
        factory.py().import("warnings")?.call_method1(
            "warn",
            (format!("Partial task group {id} was never mapped!"),),
        )?;
    }
    Ok(())
}

#[pyfunction]
fn apply_function_doc(factory: Obj<'_>, task_group: Obj<'_>) -> PyResult<()> {
    let doc = factory.getattr("function")?.getattr("__doc__")?;
    if doc.is_truthy()? {
        if !task_group.getattr("tooltip")?.is_truthy()? {
            task_group.setattr("tooltip", &doc)?;
        }
        if !task_group.getattr("doc_md")?.is_truthy()? {
            // A docstring ending in .md is literal text, even when a file exists.
            factory
                .py()
                .import("builtins")?
                .getattr("object")?
                .call_method1("__setattr__", (&task_group, "doc_md", doc))?;
        }
    }
    Ok(())
}

fn build<'p>(
    factory: &Obj<'p>,
    args: &Bound<'p, PyTuple>,
    kwargs: Option<&Dict<'p>>,
    input: Option<Obj<'p>>,
) -> PyResult<Obj<'p>> {
    let py = factory.py();
    let options = factory
        .getattr("tg_kwargs")?
        .cast_into::<PyDict>()?
        .copy()?;
    if options.contains("add_suffix_on_collision")? {
        return Err(PyTypeError::new_err(
            "got multiple values for keyword argument 'add_suffix_on_collision'",
        ));
    }
    options.set_item("add_suffix_on_collision", true)?;
    let class = if let Some(input) = input {
        options.set_item("expand_input", input)?;
        py.import(GROUP)?.getattr("MappedTaskGroup")?
    } else {
        factory.getattr("tg_class")?
    };
    let context = class.call((), Some(&options))?;
    let group = context.call_method0("__enter__")?;
    let result = apply_function_doc(factory.clone(), group.clone())
        .and_then(|()| factory.getattr("function")?.call(args, kwargs));
    match &result {
        Ok(_) => context.call_method1("__exit__", (py.None(), py.None(), py.None()))?,
        Err(err) => context.call_method1(
            "__exit__",
            (err.get_type(py), err.value(py), err.traceback(py)),
        )?,
    };
    let value = result?;
    factory.setattr("_task_group_created", true)?;
    Ok(if value.is_none() { group } else { value })
}

#[pyfunction(signature=(factory, /, *args, **kwargs))]
fn invoke<'p>(
    factory: Obj<'p>,
    args: &Bound<'p, PyTuple>,
    kwargs: Option<&Dict<'p>>,
) -> PyResult<Obj<'p>> {
    build(&factory, args, kwargs, None)
}

fn evolve<'p>(factory: &Obj<'p>, field: &str, options: Dict<'p>) -> PyResult<Obj<'p>> {
    let py = factory.py();
    let copy = py.import("attr")?.call_method(
        "evolve",
        (factory,),
        Some(&[(field, options)].into_py_dict(py)?),
    )?;
    // The new factory owns the warning for unused partials.
    factory.setattr("_task_group_created", true)?;
    Ok(copy)
}

#[pyfunction(signature=(factory, /, **kwargs))]
fn configure<'p>(factory: Obj<'p>, kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let options = factory
        .getattr("tg_kwargs")?
        .cast_into::<PyDict>()?
        .copy()?;
    if let Some(kwargs) = kwargs {
        options.call_method1("update", (kwargs,))?;
    }
    evolve(&factory, "tg_kwargs", options)
}

fn validate(factory: &Obj<'_>, method: &str, kwargs: &Dict<'_>, reason: &str) -> PyResult<()> {
    let py = factory.py();
    factory.call_method1("_validate_arg_names", (method, kwargs))?;
    py.import(MAP)?.call_method(
        "prevent_duplicates",
        (factory.getattr("partial_kwargs")?, kwargs),
        Some(&[("fail_reason", reason)].into_py_dict(py)?),
    )?;
    Ok(())
}

#[pyfunction(signature=(factory, /, **kwargs))]
fn partial<'p>(factory: Obj<'p>, kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let options = kwargs.unwrap_or_else(|| PyDict::new(factory.py()));
    validate(&factory, "partial", &options, "duplicate partial")?;
    options.call_method1("update", (factory.getattr("partial_kwargs")?,))?;
    evolve(&factory, "partial_kwargs", options)
}

fn mapped<'p>(factory: &Obj<'p>, input: Obj<'p>, keys: &Obj<'p>) -> PyResult<Obj<'p>> {
    let py = factory.py();
    py.import(MAP)?
        .call_method1("ensure_xcomarg_return_value", (input.getattr("value")?,))?;
    let args = factory
        .getattr("partial_kwargs")?
        .cast_into::<PyDict>()?
        .copy()?;
    let argument = py.import(INPUT)?.getattr("MappedArgument")?;
    for key in keys.try_iter()? {
        let key = key?;
        if !args.contains(&key)? {
            let options = [("input", &input), ("key", &key)].into_py_dict(py)?;
            args.set_item(key, argument.call((), Some(&options))?)?;
        }
    }
    build(factory, &PyTuple::empty(py), Some(&args), Some(input))
}

#[pyfunction(signature=(factory, /, **kwargs))]
fn expand<'p>(factory: Obj<'p>, kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let kwargs = kwargs
        .filter(|k| !k.is_empty())
        .ok_or_else(|| PyTypeError::new_err("no arguments to expand against"))?;
    validate(&factory, "expand", &kwargs, "mapping already partial")?;
    let input = factory
        .py()
        .import(INPUT)?
        .call_method1("DictOfListsExpandInput", (&kwargs,))?;
    mapped(&factory, input, &kwargs)
}

#[pyfunction]
fn expand_kwargs<'p>(factory: Obj<'p>, kwargs: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = factory.py();
    crate::compat::python::sdk::bases::decorator::validate_expand_kwargs(&kwargs)?;
    let params = factory
        .getattr("function_signature")?
        .getattr("parameters")?;
    for param in params.call_method0("values")?.try_iter()? {
        let param = param?;
        let kind = param.getattr("kind")?;
        if kind.eq(param.getattr("VAR_POSITIONAL")?)? || kind.eq(param.getattr("VAR_KEYWORD")?)? {
            return Err(PyTypeError::new_err(
                "calling expand_kwargs() on task group function with * or ** is not supported",
            ));
        }
    }
    let input = py
        .import(INPUT)?
        .call_method1("ListOfDictsExpandInput", (kwargs,))?;
    mapped(&factory, input, &params)
}

#[pyfunction(signature=(factory, /, *, max_iterations, until=None))]
fn repeat<'p>(
    factory: Obj<'p>,
    max_iterations: Obj<'p>,
    until: Option<Obj<'p>>,
) -> PyResult<Obj<'p>> {
    let py = factory.py();
    let options = PyDict::new(py);
    options.set_item("max_iterations", max_iterations)?;
    options.set_item("until", until)?;
    py.import("airflow.sdk.definitions._internal.loop")?
        .call_method("create_loop", (factory,), Some(&options))
}

#[pyfunction]
fn initialize(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item("tg_class", py.import(GROUP)?.getattr("TaskGroup")?)?;
    let attr = py.import("attr")?;
    let validator = attr.getattr("validators")?.call_method0("is_callable")?;
    ns.set_item(
        "function",
        attr.call_method(
            "ib",
            (),
            Some(&[("validator", validator)].into_py_dict(py)?),
        )?,
    )?;
    for name in ["tg_kwargs", "partial_kwargs"] {
        ns.set_item(
            name,
            attr.call_method(
                "ib",
                (),
                Some(&[("factory", py.get_type::<PyDict>())].into_py_dict(py)?),
            )?,
        )?;
    }
    ns.set_item(
        "_task_group_created",
        attr.call_method(
            "ib",
            (),
            Some(&[("default", false), ("init", false)].into_py_dict(py)?),
        )?,
    )?;
    let method = py.import("functools")?.getattr("partialmethod")?;
    macro_rules! methods {
        ($($name:literal => $f:ident),* $(,)?) => {
            $(ns.set_item($name, method.call1((wrap_pyfunction!($f, m)?,))?)?;)*
        };
    }
    methods!(
        "__attrs_post_init__" => post_init,
        "__del__" => finalize,
        "__call__" => invoke,
        "apply_function_doc" => apply_function_doc,
        "override" => configure,
        "partial" => partial,
        "expand" => expand,
        "expand_kwargs" => expand_kwargs,
        "loop" => repeat,
    );
    let base = py
        .import(crate::compat::python::sdk::bases::decorator::MODULE_PATH)?
        .getattr("ExpandableFactory")?;
    let factory = py
        .import("builtins")?
        .call_method1("type", ("_TaskGroupFactory", (base,), ns))?;
    m.add(
        "_TaskGroupFactory",
        attr.call_method1("define", (factory,))?,
    )?;
    m.add_function(wrap_pyfunction!(task_group, m)?)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    m.add("_riir_exec_module", wrap_pyfunction!(initialize, &m)?)?;
    Ok(m)
}
