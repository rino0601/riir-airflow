use pyo3::exceptions::{
    PyAttributeError, PyException, PyKeyError, PyRuntimeError, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyBool, PyDict, PyList, PyModule, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.param";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

// ParamsDict stores its internal mapping in a name-mangled slot.
const PARAMS_DICT_MAPPING: &str = "_ParamsDict__dict";

fn validation_error<'py>(
    py: Python<'py>,
    args: impl pyo3::call::PyCallArgs<'py>,
) -> PyResult<PyErr> {
    let error = py
        .import("airflow.sdk.exceptions")?
        .getattr("ParamValidationError")?;
    Ok(PyErr::from_value(error.call1(args)?))
}

fn py_false(py: Python<'_>) -> Bound<'_, PyAny> {
    PyBool::new(py, false).to_owned().into_any()
}

fn take_argument<'py>(
    args: &Bound<'py, PyTuple>,
    kwargs: &Bound<'py, PyDict>,
    name: &str,
    index: usize,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    if args.len() > index {
        if kwargs.contains(name)? {
            return Err(PyTypeError::new_err(format!(
                "got multiple values for argument '{name}'"
            )));
        }
        Ok(Some(args.get_item(index)?))
    } else if let Some(value) = kwargs.get_item(name)? {
        kwargs.del_item(name)?;
        Ok(Some(value))
    } else {
        Ok(None)
    }
}

fn reject_extra_kwargs(kwargs: &Bound<'_, PyDict>) -> PyResult<()> {
    if let Some((key, _)) = kwargs.iter().next() {
        return Err(PyTypeError::new_err(format!(
            "got an unexpected keyword argument '{}'",
            key.str()?
        )));
    }
    Ok(())
}

fn namespace<'py>(py: Python<'py>, doc: &str) -> PyResult<Bound<'py, PyDict>> {
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__doc__", doc)?;
    Ok(namespace)
}

fn create_class<'py>(
    module: &Bound<'py, PyModule>,
    name: &str,
    bases: Vec<Bound<'py, PyAny>>,
    namespace: Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let bases = PyTuple::new(py, bases)?;
    let prepared = py
        .import("types")?
        .call_method1("prepare_class", (name, &bases))?;
    let (metaclass, class_namespace, kwargs) =
        prepared.extract::<(Bound<'_, PyAny>, Bound<'_, PyDict>, Bound<'_, PyDict>)>()?;
    class_namespace.update(namespace.as_mapping())?;
    metaclass.call((name, &bases, class_namespace), Some(&kwargs))
}

#[pyfunction]
fn check_json(value: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = value.py();
    match py.import("json")?.getattr("dumps")?.call1((value,)) {
        Ok(_) => Ok(()),
        Err(error) if error.is_instance_of::<PyException>(py) => Err(validation_error(
            py,
            (format!(
                "All provided parameters must be json-serializable. The value '{}' is not serializable.",
                value.str()?
            ),),
        )?),
        Err(error) => Err(error),
    }
}

fn init_param_impl(
    module: &Bound<'_, PyModule>,
    param: &Bound<'_, PyAny>,
    default: &Bound<'_, PyAny>,
    description: &Bound<'_, PyAny>,
    source: &Bound<'_, PyAny>,
    kwargs: &Bound<'_, PyDict>,
) -> PyResult<()> {
    if !default.is(module.getattr("NOTSET")?) {
        param.call_method1("_check_json", (default,))?;
    }
    param.setattr("value", default)?;
    param.setattr("description", description)?;
    param.setattr(
        "schema",
        kwargs
            .get_item("schema")?
            .unwrap_or_else(|| kwargs.as_any().clone()),
    )?;
    param.setattr("source", source)
}

#[pyfunction(
    pass_module,
    signature = (param, *args, **kwargs),
    text_signature = "(self, default=NOTSET, description=None, source=None, **kwargs)"
)]
fn init_param<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<()> {
    let py = module.py();
    let kwargs = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    if args.len() > 3 {
        return Err(PyTypeError::new_err(format!(
            "Param() takes from 1 to 4 positional arguments but {} were given",
            args.len() + 1
        )));
    }
    let default = match take_argument(args, &kwargs, "default", 0)? {
        Some(value) => value,
        None => module.getattr("NOTSET")?,
    };
    let description = match take_argument(args, &kwargs, "description", 1)? {
        Some(value) => value,
        None => py.None().into_bound(py),
    };
    let source = match take_argument(args, &kwargs, "source", 2)? {
        Some(value) => value,
        None => py.None().into_bound(py),
    };
    init_param_impl(module, param, &default, &description, &source, &kwargs)
}

#[pyfunction(pass_module)]
fn copy_param<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("source", param.getattr("source")?)?;
    kwargs.set_item("schema", param.getattr("schema")?)?;
    module.getattr("Param")?.call(
        (param.getattr("value")?, param.getattr("description")?),
        Some(&kwargs),
    )
}

fn resolve_param_impl<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
    suppress: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let final_value = if value.is(module.getattr("NOTSET")?) {
        param.getattr("value")?
    } else {
        param.call_method1("_check_json", (value,))?;
        value.clone()
    };
    if final_value.is_instance(&module.getattr("NOTSET")?.get_type())? {
        return if suppress.is_truthy()? {
            Ok(py.None().into_bound(py))
        } else {
            Err(validation_error(
                py,
                ("No value passed and Param has no default value",),
            )?)
        };
    }

    if let Some(error) =
        crate::compat::schema::param_violation(&param.getattr("schema")?, &final_value)?
    {
        if suppress.is_truthy()? {
            return Ok(py.None().into_bound(py));
        }
        return Err(validation_error(py, (error,))?);
    }
    param.setattr("value", &final_value)?;
    Ok(final_value)
}

#[pyfunction(
    pass_module,
    signature = (param, *args, **kwargs),
    text_signature = "(self, value=NOTSET, suppress_exception=False)"
)]
fn resolve_param<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let kwargs = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    if args.len() > 2 {
        return Err(PyTypeError::new_err(format!(
            "resolve() takes from 1 to 3 positional arguments but {} were given",
            args.len() + 1
        )));
    }
    let value = match take_argument(args, &kwargs, "value", 0)? {
        Some(value) => value,
        None => module.getattr("NOTSET")?,
    };
    let suppress = match take_argument(args, &kwargs, "suppress_exception", 1)? {
        Some(value) => value,
        None => py_false(py),
    };
    reject_extra_kwargs(&kwargs)?;
    resolve_param_impl(module, param, &value, &suppress)
}

#[pyfunction(pass_module)]
fn dump_param<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(module.py());
    out.set_item(
        param.getattr("CLASS_IDENTIFIER")?,
        format!(
            "{}.{}",
            param.getattr("__module__")?.str()?,
            param.get_type().getattr("__name__")?.str()?
        ),
    )?;
    out.call_method1("update", (param.getattr("__dict__")?,))?;
    if param.getattr("value")?.is(module.getattr("NOTSET")?) {
        out.set_item("value", module.py().None())?;
    }
    Ok(out)
}

#[pyfunction(pass_module)]
fn has_value(module: &Bound<'_, PyModule>, param: &Bound<'_, PyAny>) -> PyResult<bool> {
    let value = param.getattr("value")?;
    Ok(!value.is(module.getattr("NOTSET")?) && !value.is_none())
}

fn attributes<'py>(
    obj: &Bound<'py, PyAny>,
    fields: &[(&str, &str)],
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(obj.py());
    for (key, attribute) in fields {
        out.set_item(key, obj.getattr(*attribute)?)?;
    }
    Ok(out)
}

#[pyfunction]
fn serialize_param<'py>(param: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    attributes(
        param,
        &[
            ("value", "value"),
            ("description", "description"),
            ("schema", "schema"),
            ("source", "source"),
        ],
    )
}

fn check_version(class: &Bound<'_, PyAny>, version: &Bound<'_, PyAny>) -> PyResult<()> {
    if version.gt(class.getattr("__version__")?)? {
        return Err(PyTypeError::new_err("serialized version > class version"));
    }
    Ok(())
}

#[pyfunction(pass_module)]
fn deserialize_param<'py>(
    module: &Bound<'py, PyModule>,
    data: &Bound<'py, PyAny>,
    version: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let class = module.getattr("Param")?;
    check_version(&class, version)?;
    let kwargs = PyDict::new(module.py());
    kwargs.set_item("schema", data.get_item("schema")?)?;
    kwargs.set_item("source", data.call_method1("get", ("source",))?)?;
    class.call(
        (data.get_item("value")?, data.get_item("description")?),
        Some(&kwargs),
    )
}

fn wrap_params<'py>(
    module: &Bound<'py, PyModule>,
    input: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(module.py());
    if input.is_truthy()? {
        let class = module.getattr("Param")?;
        for entry in input.call_method0("items")?.try_iter()? {
            let (key, value): (Bound<'_, PyAny>, Bound<'_, PyAny>) = entry?.extract()?;
            let param = if value.is_instance(&class)? {
                value
            } else {
                class.call1((value,))?
            };
            out.set_item(key, param)?;
        }
    }
    Ok(out)
}

#[pyfunction(
    pass_module,
    signature = (param, *args, **kwargs),
    text_signature = "(self, dict_obj=None, suppress_exception=False)"
)]
fn init_params_dict<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<()> {
    let py = module.py();
    let kwargs = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    if args.len() > 2 {
        return Err(PyTypeError::new_err(format!(
            "ParamsDict() takes from 1 to 3 positional arguments but {} were given",
            args.len() + 1
        )));
    }
    let dict_obj = match take_argument(args, &kwargs, "dict_obj", 0)? {
        Some(value) => value,
        None => py.None().into_bound(py),
    };
    let suppress = match take_argument(args, &kwargs, "suppress_exception", 1)? {
        Some(value) => value,
        None => py_false(py),
    };
    reject_extra_kwargs(&kwargs)?;
    let internal = wrap_params(module, &dict_obj)?;
    param.setattr(PARAMS_DICT_MAPPING, internal)?;
    param.setattr("suppress_exception", suppress)
}

fn params_mapping<'py>(param: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    param.getattr(PARAMS_DICT_MAPPING)
}

fn resolve<'py>(
    param: &Bound<'py, PyAny>,
    value: Option<&Bound<'py, PyAny>>,
    suppress: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = PyDict::new(param.py());
    if let Some(value) = value {
        kwargs.set_item("value", value)?;
    }
    kwargs.set_item("suppress_exception", suppress)?;
    param.call_method("resolve", (), Some(&kwargs))
}

fn with_param_name<'py, T>(key: &Bound<'py, PyAny>, result: PyResult<T>) -> PyResult<T> {
    let py = key.py();
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            let class = py
                .import("airflow.sdk.exceptions")?
                .getattr("ParamValidationError")?;
            if error.matches(py, &class)? {
                return Err(validation_error(
                    py,
                    (format!(
                        "Invalid input for param {}: {}",
                        key.str()?,
                        error.value(py).str()?
                    ),),
                )?);
            }
            Err(error)
        }
    }
}

fn set_param_impl(
    module: &Bound<'_, PyModule>,
    dict: &Bound<'_, PyDict>,
    suppress: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let class = module.getattr("Param")?;
    let param = if value.is_instance(&class)? {
        value.clone()
    } else if let Some(existing) = dict.get_item(key)? {
        with_param_name(key, resolve(&existing, Some(value), suppress))?;
        existing
    } else {
        class.call1((value,))?
    };
    dict.set_item(key, param)
}

fn collect_params<'py>(
    mapping: &Bound<'py, PyAny>,
    suppress: &Bound<'py, PyAny>,
    named_errors: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(mapping.py());
    for entry in mapping.call_method0("items")?.try_iter()? {
        let (key, param): (Bound<'_, PyAny>, Bound<'_, PyAny>) = entry?.extract()?;
        let value = resolve(&param, None, suppress);
        out.set_item(
            &key,
            if named_errors {
                with_param_name(&key, value)?
            } else {
                value?
            },
        )?;
    }
    Ok(out)
}

fn dump_params<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    let suppress = PyBool::new(module.py(), true).to_owned().into_any();
    collect_params(param, &suppress, false)
}

#[pyfunction(pass_module)]
fn params_dict_eq<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
    other: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let other = if other.is_instance(&module.getattr("ParamsDict")?)? {
        other.call_method0("dump")?
    } else {
        other.clone()
    };
    if other.is_instance_of::<PyDict>() {
        let equal = dump_params(module, param)?.eq(&other)?;
        Ok(PyBool::new(py, equal).to_owned().into_any())
    } else {
        Ok(py.NotImplemented().into_bound(py))
    }
}

#[pyfunction(pass_module)]
fn params_dict_hash<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
) -> PyResult<isize> {
    dump_params(module, param)?.hash()
}

#[pyfunction(pass_module)]
fn params_dict_copy<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    module
        .getattr("ParamsDict")?
        .call1((params_mapping(param)?, param.getattr("suppress_exception")?))
}

#[pyfunction(pass_module)]
fn params_dict_deepcopy<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
    memo: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let copied = py
        .import("copy")?
        .getattr("deepcopy")?
        .call1((params_mapping(param)?, memo))?;
    module
        .getattr("ParamsDict")?
        .call1((copied, param.getattr("suppress_exception")?))
}

#[pyfunction]
fn params_dict_contains(param: &Bound<'_, PyAny>, key: &Bound<'_, PyAny>) -> PyResult<bool> {
    params_mapping(param)?.contains(key)
}

#[pyfunction]
fn params_dict_len(param: &Bound<'_, PyAny>) -> PyResult<usize> {
    params_mapping(param)?.len()
}

#[pyfunction]
fn params_dict_delitem(param: &Bound<'_, PyAny>, key: &Bound<'_, PyAny>) -> PyResult<()> {
    params_mapping(param)?.del_item(key)
}

#[pyfunction]
fn params_dict_iter<'py>(param: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    params_mapping(param)?.call_method0("__iter__")
}

#[pyfunction(pass_module)]
fn params_dict_repr<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    Ok(dump_params(module, param)?.repr()?.into_any())
}

#[pyfunction(pass_module)]
fn params_dict_setitem<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let mapping = params_mapping(param)?;
    let mapping = mapping.cast_into::<PyDict>()?;
    set_param_impl(
        module,
        &mapping,
        &param.getattr("suppress_exception")?,
        key,
        value,
    )
}

#[pyfunction]
fn params_dict_getitem<'py>(
    param: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = param.py();
    let value = params_mapping(param)?.get_item(key)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("suppress_exception", param.getattr("suppress_exception")?)?;
    value.call_method("resolve", (), Some(&kwargs))
}

#[pyfunction]
fn params_dict_get_param<'py>(
    param: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    params_mapping(param)?.get_item(key)
}

#[pyfunction(pass_module)]
fn params_dict_items<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    module
        .py()
        .import("collections.abc")?
        .getattr("ItemsView")?
        .call1((params_mapping(param)?,))
}

#[pyfunction(pass_module)]
fn params_dict_values<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    module
        .py()
        .import("collections.abc")?
        .getattr("ValuesView")?
        .call1((params_mapping(param)?,))
}

#[pyfunction(pass_module, signature = (param, *args, **kwargs))]
fn params_dict_update<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<()> {
    let py = module.py();
    let kwargs = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    let update = py
        .import("collections.abc")?
        .getattr("MutableMapping")?
        .getattr("update")?;
    if args.len() == 1 && kwargs.is_empty() {
        let other = args.get_item(0)?;
        if other.is_instance(&module.getattr("ParamsDict")?)? {
            return update.call1((param, params_mapping(&other)?)).map(|_| ());
        }
    }
    let mut positional = Vec::with_capacity(args.len() + 1);
    positional.push(param.clone());
    for value in args.iter() {
        positional.push(value);
    }
    update
        .call(PyTuple::new(py, positional)?, Some(&kwargs))
        .map(|_| ())
}

#[pyfunction(pass_module)]
fn params_dict_dump<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    dump_params(module, param)
}

#[pyfunction]
fn params_dict_validate<'py>(param: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let suppress = param.getattr("suppress_exception")?;
    collect_params(param, &suppress, true)
}

#[pyfunction(pass_module)]
fn params_dict_serialize<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    dump_params(module, param)
}

#[pyfunction(pass_module)]
fn params_dict_deserialize<'py>(
    module: &Bound<'py, PyModule>,
    data: &Bound<'py, PyAny>,
    version: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let class = module.getattr("ParamsDict")?;
    check_version(&class, version)?;
    class.call1((data,))
}

fn fill_sources(dict: &Bound<'_, PyDict>, source: &Bound<'_, PyAny>) -> PyResult<()> {
    for key in dict.try_iter()? {
        let param = dict.as_any().get_item(key?)?;
        if param.getattr("source")?.is_none() {
            param.setattr("source", source)?;
        }
    }
    Ok(())
}

#[pyfunction]
fn params_dict_fill_source(
    param: &Bound<'_, PyAny>,
    source: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let py = param.py();
    let mapping = params_mapping(param)?.cast_into::<PyDict>()?;
    let source = match source {
        Some(source) => source.clone(),
        None => py.None().into_bound(py),
    };
    fill_sources(&mapping, &source)
}

fn filter_sources<'py>(
    module: &Bound<'py, PyModule>,
    dict: &Bound<'py, PyDict>,
    source: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let filtered = PyDict::new(module.py());
    for entry in dict.call_method0("items")?.try_iter()? {
        let (key, param): (Bound<'_, PyAny>, Bound<'_, PyAny>) = entry?.extract()?;
        if param.getattr("source")?.eq(source)? {
            filtered.set_item(key, param)?;
        }
    }
    module.getattr("ParamsDict")?.call1((filtered,))
}

#[pyfunction(pass_module)]
fn params_dict_filter<'py>(
    module: &Bound<'py, PyModule>,
    params: &Bound<'py, PyAny>,
    source: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let mapping = params_mapping(params)?.cast_into::<PyDict>()?;
    filter_sources(module, &mapping, source)
}

fn init_dag_param_impl(
    module: &Bound<'_, PyModule>,
    param: &Bound<'_, PyAny>,
    dag: &Bound<'_, PyAny>,
    name: &Bound<'_, PyAny>,
    default: &Bound<'_, PyAny>,
) -> PyResult<()> {
    if !default.is(module.getattr("NOTSET")?) {
        dag.getattr("params")?.set_item(name, default)?;
    }
    param.setattr("_name", name)?;
    param.setattr("_default", default)?;
    param.setattr("current_dag", dag)
}

#[pyfunction(
    pass_module,
    signature = (param, *args, **kwargs),
    text_signature = "(self, current_dag, name, default=NOTSET)"
)]
fn init_dag_param<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<()> {
    let py = module.py();
    let kwargs = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    if args.len() > 3 {
        return Err(PyTypeError::new_err(format!(
            "DagParam() takes from 3 to 4 positional arguments but {} were given",
            args.len() + 1
        )));
    }
    let current_dag = take_argument(args, &kwargs, "current_dag", 0)?
        .ok_or_else(|| PyTypeError::new_err("missing required argument: 'current_dag'"))?;
    let name = take_argument(args, &kwargs, "name", 1)?
        .ok_or_else(|| PyTypeError::new_err("missing required argument: 'name'"))?;
    let default = match take_argument(args, &kwargs, "default", 2)? {
        Some(value) => value,
        None => module.getattr("NOTSET")?,
    };
    reject_extra_kwargs(&kwargs)?;
    init_dag_param_impl(module, param, &current_dag, &name, &default)
}

fn resolve_dag_param_impl<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let name = param.getattr("_name")?;
    let from_run = || {
        let conf = context.get_item("dag_run")?.getattr("conf")?;
        if conf.is_truthy()? {
            return conf.get_item(&name).map(Some);
        }
        Ok(None)
    };
    match from_run() {
        Ok(Some(value)) => return Ok(value),
        Ok(None) => (),
        Err(error) if error.is_instance_of::<PyKeyError>(py) => (),
        Err(error) => return Err(error),
    }
    let default = param.getattr("_default")?;
    if !default.is(module.getattr("NOTSET")?) {
        return Ok(default);
    }
    match context
        .get_item("params")
        .and_then(|params| params.get_item(&name))
    {
        Err(error) if error.is_instance_of::<PyKeyError>(py) => Err(PyRuntimeError::new_err(
            format!("No value could be resolved for parameter {}", name.str()?),
        )),
        result => result,
    }
}

#[pyfunction(pass_module)]
fn dag_param_resolve<'py>(
    module: &Bound<'py, PyModule>,
    param: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    resolve_dag_param_impl(module, param, context)
}

#[pyfunction]
fn dag_param_iter_references<'py>(param: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    Ok(PyTuple::empty(param.py()).into_any())
}

#[pyfunction]
fn dag_param_serialize<'py>(param: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let data = PyDict::new(param.py());
    data.set_item("dag_id", param.getattr("current_dag")?.getattr("dag_id")?)?;
    data.set_item("name", param.getattr("_name")?)?;
    data.set_item("default", param.getattr("_default")?)?;
    Ok(data)
}

#[pyfunction]
fn dag_param_deserialize<'py>(
    class: &Bound<'py, PyAny>,
    data: &Bound<'py, PyAny>,
    dags: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let dag_id = data.get_item("dag_id")?;
    let dag = dags.call_method1("get", (&dag_id,))?;
    if !dag.is_truthy()? {
        return Err(PyValueError::new_err(format!(
            "Dag with id {} not found.",
            dag_id.str()?
        )));
    }
    let kwargs = PyDict::new(class.py());
    kwargs.set_item("current_dag", dag)?;
    kwargs.set_item("name", data.get_item("name")?)?;
    kwargs.set_item("default", data.get_item("default")?)?;
    class.call((), Some(&kwargs))
}

#[pyfunction(pass_module, signature = (dag, task, dagrun_conf, *, suppress_exception))]
fn process_params<'py>(
    module: &Bound<'py, PyModule>,
    dag: &Bound<'py, PyAny>,
    task: &Bound<'py, PyAny>,
    dagrun_conf: &Bound<'py, PyAny>,
    suppress_exception: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let conf = py.import("airflow.sdk.configuration")?.getattr("conf")?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("suppress_exception", suppress_exception)?;
    let params = module.getattr("ParamsDict")?.call((), Some(&kwargs))?;
    if let Err(error) = dag
        .getattr("params")
        .and_then(|dag_params| params.call_method1("update", (dag_params,)))
        && !error.is_instance_of::<PyAttributeError>(py)
    {
        return Err(error);
    }
    let task_params = task.getattr("params")?;
    if task_params.is_truthy()? {
        params.call_method1("update", (task_params,))?;
    }
    if conf
        .call_method1("getboolean", ("core", "dag_run_conf_overrides_params"))?
        .is_truthy()?
        && dagrun_conf.is_truthy()?
    {
        py.import("logging")?
            .call_method1("getLogger", (MODULE_PATH,))?
            .call_method1(
                "debug",
                (
                    "Updating task params (%s) with DagRun.conf (%s)",
                    &params,
                    dagrun_conf,
                ),
            )?;
        params.call_method1("update", (dagrun_conf,))?;
    }
    params.call_method0("validate")
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    if !module.hasattr("NOTSET")? {
        // Installed SDK consumers compare defaults and XCom references by identity.
        let types = py.import("airflow.sdk.definitions._internal.types")?;
        for name in ["NOTSET", "ArgNotSet"] {
            module.add(name, types.getattr(name)?)?;
        }
        let mixins = py.import("airflow.sdk.definitions._internal.mixins")?;
        for name in ["ResolveMixin", "DependencyMixin"] {
            module.add(name, mixins.getattr(name)?)?;
        }
    }
    let collections_abc = py.import("collections.abc")?;
    module.add("ItemsView", collections_abc.getattr("ItemsView")?)?;
    module.add("ValuesView", collections_abc.getattr("ValuesView")?)?;
    module.add("MutableMapping", collections_abc.getattr("MutableMapping")?)?;
    module.add("deepcopy", py.import("copy")?.getattr("deepcopy")?)?;
    module.add(
        "__all__",
        PyList::new(py, ["DagParam", "Param", "ParamsDict", "process_params"])?,
    )?;
    module.add_function(wrap_pyfunction!(process_params, module)?)?;

    let builtins = py.import("builtins")?;
    let property = builtins.getattr("property")?;
    let staticmethod = builtins.getattr("staticmethod")?;
    let classmethod = builtins.getattr("classmethod")?;
    let partialmethod = py.import("functools")?.getattr("partialmethod")?;

    let param = namespace(py, "A default value and its JSON Schema validation rules.")?;
    param.set_item("__version__", 1i32)?;
    param.set_item("CLASS_IDENTIFIER", "__class")?;
    param.set_item(
        "__init__",
        partialmethod.call1((wrap_pyfunction!(init_param, module)?,))?,
    )?;
    param.set_item(
        "__copy__",
        partialmethod.call1((wrap_pyfunction!(copy_param, module)?,))?,
    )?;
    param.set_item(
        "_check_json",
        staticmethod.call1((wrap_pyfunction!(check_json, module)?,))?,
    )?;
    param.set_item(
        "resolve",
        partialmethod.call1((wrap_pyfunction!(resolve_param, module)?,))?,
    )?;
    param.set_item(
        "dump",
        partialmethod.call1((wrap_pyfunction!(dump_param, module)?,))?,
    )?;
    param.set_item(
        "has_value",
        property.call1((wrap_pyfunction!(has_value, module)?,))?,
    )?;
    param.set_item(
        "serialize",
        partialmethod.call1((wrap_pyfunction!(serialize_param, module)?,))?,
    )?;
    param.set_item(
        "deserialize",
        staticmethod.call1((wrap_pyfunction!(deserialize_param, module)?,))?,
    )?;
    module.add("Param", create_class(module, "Param", vec![], param)?)?;

    let params = namespace(
        py,
        "A mutable mapping that stores Params and resolves values on lookup.",
    )?;
    params.set_item("__version__", 1i32)?;
    params.set_item(
        "__slots__",
        PyList::new(py, ["__dict", "suppress_exception"])?,
    )?;
    params.set_item(
        "__init__",
        partialmethod.call1((wrap_pyfunction!(init_params_dict, module)?,))?,
    )?;
    params.set_item(
        "__eq__",
        partialmethod.call1((wrap_pyfunction!(params_dict_eq, module)?,))?,
    )?;
    params.set_item(
        "__hash__",
        partialmethod.call1((wrap_pyfunction!(params_dict_hash, module)?,))?,
    )?;
    params.set_item(
        "__copy__",
        partialmethod.call1((wrap_pyfunction!(params_dict_copy, module)?,))?,
    )?;
    params.set_item(
        "__deepcopy__",
        partialmethod.call1((wrap_pyfunction!(params_dict_deepcopy, module)?,))?,
    )?;
    params.set_item(
        "__contains__",
        partialmethod.call1((wrap_pyfunction!(params_dict_contains, module)?,))?,
    )?;
    params.set_item(
        "__len__",
        partialmethod.call1((wrap_pyfunction!(params_dict_len, module)?,))?,
    )?;
    params.set_item(
        "__delitem__",
        partialmethod.call1((wrap_pyfunction!(params_dict_delitem, module)?,))?,
    )?;
    params.set_item(
        "__iter__",
        partialmethod.call1((wrap_pyfunction!(params_dict_iter, module)?,))?,
    )?;
    params.set_item(
        "__repr__",
        partialmethod.call1((wrap_pyfunction!(params_dict_repr, module)?,))?,
    )?;
    params.set_item(
        "__setitem__",
        partialmethod.call1((wrap_pyfunction!(params_dict_setitem, module)?,))?,
    )?;
    params.set_item(
        "__getitem__",
        partialmethod.call1((wrap_pyfunction!(params_dict_getitem, module)?,))?,
    )?;
    params.set_item(
        "get_param",
        partialmethod.call1((wrap_pyfunction!(params_dict_get_param, module)?,))?,
    )?;
    params.set_item(
        "items",
        partialmethod.call1((wrap_pyfunction!(params_dict_items, module)?,))?,
    )?;
    params.set_item(
        "values",
        partialmethod.call1((wrap_pyfunction!(params_dict_values, module)?,))?,
    )?;
    params.set_item(
        "update",
        partialmethod.call1((wrap_pyfunction!(params_dict_update, module)?,))?,
    )?;
    params.set_item(
        "dump",
        partialmethod.call1((wrap_pyfunction!(params_dict_dump, module)?,))?,
    )?;
    params.set_item(
        "validate",
        partialmethod.call1((wrap_pyfunction!(params_dict_validate, module)?,))?,
    )?;
    params.set_item(
        "serialize",
        partialmethod.call1((wrap_pyfunction!(params_dict_serialize, module)?,))?,
    )?;
    params.set_item(
        "deserialize",
        staticmethod.call1((wrap_pyfunction!(params_dict_deserialize, module)?,))?,
    )?;
    params.set_item(
        "_fill_missing_param_source",
        partialmethod.call1((wrap_pyfunction!(params_dict_fill_source, module)?,))?,
    )?;
    params.set_item(
        "filter_params_by_source",
        staticmethod.call1((wrap_pyfunction!(params_dict_filter, module)?,))?,
    )?;
    module.add(
        "ParamsDict",
        create_class(
            module,
            "ParamsDict",
            vec![collections_abc.getattr("MutableMapping")?],
            params,
        )?,
    )?;

    let dag_param = namespace(py, "A reference to a parameter in a DAG run's context.")?;
    dag_param.set_item(
        "__init__",
        partialmethod.call1((wrap_pyfunction!(init_dag_param, module)?,))?,
    )?;
    dag_param.set_item(
        "iter_references",
        partialmethod.call1((wrap_pyfunction!(dag_param_iter_references, module)?,))?,
    )?;
    dag_param.set_item(
        "resolve",
        partialmethod.call1((wrap_pyfunction!(dag_param_resolve, module)?,))?,
    )?;
    dag_param.set_item(
        "serialize",
        partialmethod.call1((wrap_pyfunction!(dag_param_serialize, module)?,))?,
    )?;
    dag_param.set_item(
        "deserialize",
        classmethod.call1((wrap_pyfunction!(dag_param_deserialize, module)?,))?,
    )?;
    module.add(
        "DagParam",
        create_class(
            module,
            "DagParam",
            vec![module.getattr("ResolveMixin")?],
            dag_param,
        )?,
    )?;
    Ok(())
}

#[pyfunction]
pub(crate) fn standalone(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let sentinel = create_class(
        module,
        "ArgNotSet",
        vec![],
        namespace(py, "Missing argument.")?,
    )?;
    module.add("NOTSET", sentinel.call0()?)?;
    module.add("ArgNotSet", sentinel)?;
    let dependency = namespace(py, "An object that participates in task dependencies.")?;
    crate::compat::dag_node::bind_dependency(module, &dependency)?;
    module.add(
        "DependencyMixin",
        create_class(module, "DependencyMixin", vec![], dependency)?,
    )?;
    // DagParam and XComArg both supply resolve and iter_references.
    module.add(
        "ResolveMixin",
        create_class(
            module,
            "ResolveMixin",
            vec![],
            namespace(py, "A runtime-resolved value.")?,
        )?,
    )?;
    _riir_exec_module(module)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || {
            let module = PyModule::new(py, MODULE_PATH)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            Ok::<_, PyErr>(module.unbind())
        })?
        .bind(py)
        .clone())
}
