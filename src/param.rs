use pyo3::exceptions::{
    PyAttributeError, PyException, PyKeyError, PyRuntimeError, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyModule};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.param";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

fn validation_error<'py>(
    py: Python<'py>,
    args: impl pyo3::call::PyCallArgs<'py>,
) -> PyResult<PyErr> {
    let error = py
        .import("airflow.sdk.exceptions")?
        .getattr("ParamValidationError")?;
    Ok(PyErr::from_value(error.call1(args)?))
}

#[pyfunction]
fn _check_json(value: &Bound<'_, PyAny>) -> PyResult<()> {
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

#[pyfunction(pass_module)]
fn _init_param(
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

#[pyfunction(pass_module)]
fn _resolve_param<'py>(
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
    let is_set = py
        .import("airflow.sdk.definitions._internal.types")?
        .getattr("is_arg_set")?
        .call1((&final_value,))?
        .is_truthy()?;
    if !is_set {
        return if suppress.is_truthy()? {
            Ok(py.None().into_bound(py))
        } else {
            Err(validation_error(
                py,
                ("No value passed and Param has no default value",),
            )?)
        };
    }

    let schema = py.import("jsonschema")?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("format_checker", schema.getattr("FormatChecker")?.call0()?)?;
    if let Err(error) = schema
        .getattr("validate")?
        .call((&final_value, param.getattr("schema")?), Some(&kwargs))
    {
        if !error.matches(py, schema.getattr("ValidationError")?)? {
            return Err(error);
        }
        if suppress.is_truthy()? {
            return Ok(py.None().into_bound(py));
        }
        return Err(validation_error(py, (error.value(py),))?);
    }
    param.setattr("value", &final_value)?;
    Ok(final_value)
}

#[pyfunction(pass_module)]
fn _dump_param<'py>(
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
fn _serialize_param<'py>(param: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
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
fn _deserialize_param<'py>(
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

#[pyfunction(pass_module)]
fn _wrap_params<'py>(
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

#[pyfunction(pass_module)]
fn _set_param(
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

#[pyfunction]
fn _collect_params<'py>(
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

#[pyfunction(pass_module)]
fn _deserialize_mapping<'py>(
    module: &Bound<'py, PyModule>,
    data: &Bound<'py, PyAny>,
    version: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let class = module.getattr("ParamsDict")?;
    check_version(&class, version)?;
    class.call1((data,))
}

#[pyfunction]
fn _fill_sources(dict: &Bound<'_, PyDict>, source: &Bound<'_, PyAny>) -> PyResult<()> {
    for key in dict.try_iter()? {
        let param = dict.as_any().get_item(key?)?;
        if param.getattr("source")?.is_none() {
            param.setattr("source", source)?;
        }
    }
    Ok(())
}

#[pyfunction(pass_module)]
fn _filter_sources<'py>(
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
fn _init_dag_param(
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

#[pyfunction(pass_module)]
fn _resolve_dag_param<'py>(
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

#[pyfunction]
fn _serialize_dag_param<'py>(param: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let data = PyDict::new(param.py());
    data.set_item("dag_id", param.getattr("current_dag")?.getattr("dag_id")?)?;
    data.set_item("name", param.getattr("_name")?)?;
    data.set_item("default", param.getattr("_default")?)?;
    Ok(data)
}

#[pyfunction]
fn _deserialize_dag_param<'py>(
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
    for function in [
        wrap_pyfunction!(_check_json, module)?,
        wrap_pyfunction!(_init_param, module)?,
        wrap_pyfunction!(_resolve_param, module)?,
        wrap_pyfunction!(_dump_param, module)?,
        wrap_pyfunction!(_serialize_param, module)?,
        wrap_pyfunction!(_deserialize_param, module)?,
        wrap_pyfunction!(_wrap_params, module)?,
        wrap_pyfunction!(_set_param, module)?,
        wrap_pyfunction!(_collect_params, module)?,
        wrap_pyfunction!(_deserialize_mapping, module)?,
        wrap_pyfunction!(_fill_sources, module)?,
        wrap_pyfunction!(_filter_sources, module)?,
        wrap_pyfunction!(_init_dag_param, module)?,
        wrap_pyfunction!(_resolve_dag_param, module)?,
        wrap_pyfunction!(_serialize_dag_param, module)?,
        wrap_pyfunction!(_deserialize_dag_param, module)?,
        wrap_pyfunction!(process_params, module)?,
    ] {
        module.add_function(function)?;
    }
    module.py().run(
        &std::ffi::CString::new(include_str!("param/declarations.py"))
            .expect("param declarations contain no NUL"),
        Some(&module.dict()),
        None,
    )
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
