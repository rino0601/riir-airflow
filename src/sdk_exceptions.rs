use pyo3::call::PyCallArgs;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PyString, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.exceptions";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction(signature = (error, /, **fields))]
pub(crate) fn _set_fields(
    error: &Bound<'_, PyAny>,
    fields: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    if let Some(fields) = fields {
        for (name, value) in fields {
            error.setattr(name.cast_into::<PyString>()?, value)?;
        }
    }
    Ok(())
}

#[pyfunction(signature = (error, *fields))]
fn _serialize<'py>(
    error: &Bound<'py, PyAny>,
    fields: &Bound<'py, PyTuple>,
) -> PyResult<(
    Bound<'py, PyString>,
    Bound<'py, PyTuple>,
    Bound<'py, PyDict>,
)> {
    let name = _exception_path(error)?;
    let kwargs = PyDict::new(error.py());
    let args = if fields.is_empty() {
        PyTuple::new(error.py(), [error.str()?])?
    } else {
        for field in fields {
            let field = field.cast_into::<PyString>()?;
            kwargs.set_item(&field, error.getattr(&field)?)?;
        }
        PyTuple::empty(error.py())
    };
    Ok((name, args, kwargs))
}

#[pyfunction]
pub(crate) fn _exception_path<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    let cls = error.getattr("__class__")?;
    format_message(
        error.py(),
        "{}.{}",
        (cls.getattr("__module__")?, cls.getattr("__name__")?),
    )
}

// Keep Python's formatting protocol and Unicode strings throughout.
pub(crate) fn format_message<'py>(
    py: Python<'py>,
    template: &str,
    args: impl PyCallArgs<'py>,
) -> PyResult<Bound<'py, PyString>> {
    Ok(PyString::new(py, template)
        .call_method1("format", args)?
        .cast_into()?)
}

#[pyfunction]
fn _runtime_message<'py>(response: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        response.py(),
        "{}: {}",
        (
            response.getattr("error")?.getattr("value")?,
            response.getattr("detail")?,
        ),
    )
}

#[pyfunction]
fn _missing_mapping_message() -> &'static str {
    "did not push XCom for task mapping"
}

#[pyfunction]
fn _unmappable_message<'py>(args: &Bound<'py, PyTuple>) -> PyResult<Bound<'py, PyString>> {
    let mut typename = args.get_item(0)?.get_type().getattr("__qualname__")?;
    for arg in args.iter().skip(1) {
        typename = format_message(
            args.py(),
            "{}[{}]",
            (typename, arg.get_type().getattr("__qualname__")?),
        )?
        .into_any();
    }
    format_message(args.py(), "unmappable return type {!r}", (typename,))
}

#[pyfunction]
fn _render_asset_key<'py>(key: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    let asset = key.py().import("airflow.sdk.definitions.asset")?;
    if key.is_instance(&asset.getattr("AssetUniqueKey")?)? {
        format_message(
            key.py(),
            "Asset(name={!r}, uri={!r})",
            (key.getattr("name")?, key.getattr("uri")?),
        )
    } else if key.is_instance(&asset.getattr("AssetNameRef")?)? {
        format_message(key.py(), "Asset.ref(name={!r})", (key.getattr("name")?,))
    } else if key.is_instance(&asset.getattr("AssetUriRef")?)? {
        format_message(key.py(), "Asset.ref(uri={!r})", (key.getattr("uri")?,))
    } else {
        key.repr()
    }
}

#[pyfunction]
fn _inactive_assets_message<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    let messages = error
        .getattr("inactive_asset_keys")?
        .try_iter()?
        .map(|key| error.call_method1("_render_asset_key", (key?,)))
        .collect::<PyResult<Vec<_>>>()?;
    let messages = PyList::new(error.py(), messages)?;
    Ok(PyString::new(error.py(), ", ")
        .call_method1("join", (messages,))?
        .cast_into()?)
}

#[pyfunction]
fn _inactive_assets_error<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        error.py(),
        "{}: {}",
        (
            error.getattr("main_message")?,
            error.getattr("inactive_assets_message")?,
        ),
    )
}

#[pyfunction]
fn _deferred_repr<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        error.py(),
        "<TaskDeferred trigger={} method={}>",
        (error.getattr("trigger")?, error.getattr("method_name")?),
    )
}

#[pyfunction]
fn _awaiting_input_repr<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        error.py(),
        "<TaskAwaitingInput method={}>",
        (error.getattr("method_name")?,),
    )
}

#[pyfunction]
fn _xcom_not_found<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        error.py(),
        r#"XComArg result from {} at {} with key="{}" is not found!"#,
        (
            error.getattr("task_id")?,
            error.getattr("dag_id")?,
            error.getattr("key")?,
        ),
    )
}

#[pyfunction]
fn _task_in_group<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    let existing_group_id = error.getattr("existing_group_id")?;
    let existing_group = if existing_group_id.is_none() {
        PyString::new(error.py(), "the DAG's root group")
    } else {
        format_message(error.py(), "group {!r}", (existing_group_id,))?
    };
    format_message(
        error.py(),
        "cannot add {!r} to {!r} (already in {})",
        (
            error.getattr("task_id")?,
            error.getattr("new_group_id")?,
            existing_group,
        ),
    )
}

#[pyfunction]
fn _node_not_found<'py>(args: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    if args.is_truthy()? {
        args.get_item(0)?.str()
    } else {
        Ok(PyString::new(args.py(), ""))
    }
}

#[pyfunction]
fn _check_fail_fast(
    cls: &Bound<'_, PyAny>,
    fail_fast: &Bound<'_, PyAny>,
    trigger_rule: &Bound<'_, PyAny>,
) -> PyResult<()> {
    if fail_fast.is_truthy()? && !cls.getattr("_allowed_rules")?.contains(trigger_rule)? {
        return Err(PyErr::from_value(cls.call0()?));
    }
    Ok(())
}

#[pyfunction]
fn _fail_fast_message<'py>(all_success: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        all_success.py(),
        "A 'fail_fast' dag can only have {} trigger rule",
        (all_success,),
    )
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(_set_fields, module)?)?;
    module.add_function(wrap_pyfunction!(_serialize, module)?)?;
    module.add_function(wrap_pyfunction!(_runtime_message, module)?)?;
    module.add_function(wrap_pyfunction!(_missing_mapping_message, module)?)?;
    module.add_function(wrap_pyfunction!(_unmappable_message, module)?)?;
    module.add_function(wrap_pyfunction!(_render_asset_key, module)?)?;
    module.add_function(wrap_pyfunction!(_inactive_assets_message, module)?)?;
    module.add_function(wrap_pyfunction!(_inactive_assets_error, module)?)?;
    module.add_function(wrap_pyfunction!(_deferred_repr, module)?)?;
    module.add_function(wrap_pyfunction!(_awaiting_input_repr, module)?)?;
    module.add_function(wrap_pyfunction!(_xcom_not_found, module)?)?;
    module.add_function(wrap_pyfunction!(_task_in_group, module)?)?;
    module.add_function(wrap_pyfunction!(_node_not_found, module)?)?;
    module.add_function(wrap_pyfunction!(_check_fail_fast, module)?)?;
    module.add_function(wrap_pyfunction!(_fail_fast_message, module)?)?;
    // CPython supplies exception subclassing, multiple inheritance, and constructor binding.
    module.py().run(
        &std::ffi::CString::new(include_str!("sdk_exceptions/declarations.py"))
            .expect("exception declarations contain no NUL"),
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
