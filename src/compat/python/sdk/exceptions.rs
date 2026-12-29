use pyo3::call::PyCallArgs;
use pyo3::exceptions::{
    PyBaseException, PyDeprecationWarning, PyException, PyKeyError, PyPermissionError, PyTypeError,
    PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyCFunction, PyDict, PyList, PyString, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.sdk.exceptions";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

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

fn _missing_mapping_message() -> &'static str {
    "did not push XCom for task mapping"
}

fn _unmappable_message<'py>(args: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    let mut typename = args.get_item(0)?.get_type().getattr("__qualname__")?;
    for arg in args.try_iter()?.skip(1) {
        typename = format_message(
            args.py(),
            "{}[{}]",
            (typename, arg?.get_type().getattr("__qualname__")?),
        )?
        .into_any();
    }
    format_message(args.py(), "unmappable return type {!r}", (typename,))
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

#[pyfunction(name = "__str__")]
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

#[pyfunction(name = "__repr__")]
fn _deferred_repr<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        error.py(),
        "<TaskDeferred trigger={} method={}>",
        (error.getattr("trigger")?, error.getattr("method_name")?),
    )
}

#[pyfunction(name = "__repr__")]
fn _awaiting_input_repr<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        error.py(),
        "<TaskAwaitingInput method={}>",
        (error.getattr("method_name")?,),
    )
}

#[pyfunction(name = "__str__")]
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

#[pyfunction(name = "__str__")]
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

fn _node_not_found<'py>(args: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    if args.is_truthy()? {
        args.get_item(0)?.str()
    } else {
        Ok(PyString::new(args.py(), ""))
    }
}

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

fn _fail_fast_message<'py>(all_success: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        all_success.py(),
        "A 'fail_fast' dag can only have {} trigger rule",
        (all_success,),
    )
}

#[pyfunction(name = "__str__")]
fn _missing_mapping_str(_error: &Bound<'_, PyAny>) -> &'static str {
    _missing_mapping_message()
}

#[pyfunction(name = "__init__", signature = (error, value, *values))]
fn _unmappable_init<'py>(
    error: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
    values: &Bound<'py, PyTuple>,
) -> PyResult<()> {
    let args: Vec<_> = std::iter::once(value.clone())
        .chain(values.iter())
        .collect();
    init_base(
        error,
        "UnmappableXComTypePushed",
        PyTuple::new(error.py(), args)?,
    )
}

#[pyfunction(name = "__str__")]
fn _unmappable_str<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    _unmappable_message(&error.getattr("args")?)
}

#[pyfunction(name = "__str__")]
fn _node_not_found_str<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    _node_not_found(&error.getattr("args")?)
}

#[pyfunction(name = "check", signature = (cls, *, fail_fast, trigger_rule))]
fn _fail_fast_check(
    cls: &Bound<'_, PyAny>,
    fail_fast: &Bound<'_, PyAny>,
    trigger_rule: &Bound<'_, PyAny>,
) -> PyResult<()> {
    _check_fail_fast(cls, fail_fast, trigger_rule)
}

#[pyfunction(name = "__str__")]
fn _fail_fast_str<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    let all_success = error
        .py()
        .import("airflow.sdk")?
        .getattr("TriggerRule")?
        .getattr("ALL_SUCCESS")?;
    _fail_fast_message(&all_success)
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

fn serialize<'py>(
    error: &Bound<'py, PyAny>,
    fields: &[&str],
) -> PyResult<(
    Bound<'py, PyString>,
    Bound<'py, PyTuple>,
    Bound<'py, PyDict>,
)> {
    let py = error.py();
    let name = _exception_path(error)?;
    let kwargs = PyDict::new(py);
    let args = if fields.is_empty() {
        PyTuple::new(py, [error.str()?])?
    } else {
        for field in fields {
            kwargs.set_item(*field, error.getattr(*field)?)?;
        }
        PyTuple::empty(py)
    };
    Ok((name, args, kwargs))
}

#[pyfunction(name = "serialize")]
fn _base_serialize<'py>(
    error: &Bound<'py, PyAny>,
) -> PyResult<(
    Bound<'py, PyString>,
    Bound<'py, PyTuple>,
    Bound<'py, PyDict>,
)> {
    serialize(error, &[])
}

#[pyfunction(name = "serialize")]
fn _reschedule_serialize<'py>(
    error: &Bound<'py, PyAny>,
) -> PyResult<(
    Bound<'py, PyString>,
    Bound<'py, PyTuple>,
    Bound<'py, PyDict>,
)> {
    serialize(error, &["reschedule_date"])
}

#[pyfunction(name = "serialize")]
fn _deferred_serialize<'py>(
    error: &Bound<'py, PyAny>,
) -> PyResult<(
    Bound<'py, PyString>,
    Bound<'py, PyTuple>,
    Bound<'py, PyDict>,
)> {
    serialize(error, &["trigger", "method_name", "kwargs", "timeout"])
}

#[pyfunction(name = "serialize")]
fn _awaiting_input_serialize<'py>(
    error: &Bound<'py, PyAny>,
) -> PyResult<(
    Bound<'py, PyString>,
    Bound<'py, PyTuple>,
    Bound<'py, PyDict>,
)> {
    serialize(error, &["method_name", "kwargs", "timeout"])
}

#[pyfunction(name = "serialize")]
fn _xcom_not_found_serialize<'py>(
    error: &Bound<'py, PyAny>,
) -> PyResult<(
    Bound<'py, PyString>,
    Bound<'py, PyTuple>,
    Bound<'py, PyDict>,
)> {
    serialize(error, &["dag_id", "task_id", "key"])
}

fn init_base<'py>(
    instance: &Bound<'py, PyAny>,
    defining_class: &str,
    args: impl PyCallArgs<'py>,
) -> PyResult<()> {
    let py = instance.py();
    let class = py.import(MODULE_PATH)?.getattr(defining_class)?;
    let parent = py
        .import("builtins")?
        .getattr("super")?
        .call1((class, instance))?;
    parent.getattr("__init__")?.call1(args)?;
    Ok(())
}

#[pyfunction(name = "__init__")]
fn _runtime_error_init<'py>(slf: &Bound<'py, PyAny>, error: &Bound<'py, PyAny>) -> PyResult<()> {
    slf.setattr("error", error)?;
    let message = _runtime_message(error)?;
    init_base(slf, "AirflowRuntimeError", (message,))
}

#[pyfunction(name = "__init__")]
fn _inactive_assets_init<'py>(
    error: &Bound<'py, PyAny>,
    inactive_asset_keys: &Bound<'py, PyAny>,
) -> PyResult<()> {
    error.setattr("inactive_asset_keys", inactive_asset_keys)
}

#[pyfunction(name = "__init__")]
fn _reschedule_init<'py>(
    error: &Bound<'py, PyAny>,
    reschedule_date: &Bound<'py, PyAny>,
) -> PyResult<()> {
    init_base(error, "AirflowRescheduleException", ())?;
    error.setattr("reschedule_date", reschedule_date)
}

#[pyfunction(name = "__init__", signature = (error, *, trigger, method_name, kwargs=None, timeout=None))]
fn _deferred_init<'py>(
    error: &Bound<'py, PyAny>,
    trigger: &Bound<'py, PyAny>,
    method_name: &Bound<'py, PyAny>,
    kwargs: Option<&Bound<'py, PyAny>>,
    timeout: Option<&Bound<'py, PyAny>>,
) -> PyResult<()> {
    let py = error.py();
    let none = py.None().into_bound(py);
    init_base(error, "TaskDeferred", ())?;
    error.setattr("trigger", trigger)?;
    error.setattr("method_name", method_name)?;
    error.setattr("kwargs", kwargs.unwrap_or(&none))?;
    error.setattr("timeout", timeout.unwrap_or(&none))
}

#[pyfunction(name = "__init__", signature = (error, *, method_name, kwargs=None, timeout=None))]
fn _awaiting_input_init<'py>(
    error: &Bound<'py, PyAny>,
    method_name: &Bound<'py, PyAny>,
    kwargs: Option<&Bound<'py, PyAny>>,
    timeout: Option<&Bound<'py, PyAny>>,
) -> PyResult<()> {
    let py = error.py();
    let none = py.None().into_bound(py);
    init_base(error, "TaskAwaitingInput", ())?;
    error.setattr("method_name", method_name)?;
    error.setattr("kwargs", kwargs.unwrap_or(&none))?;
    error.setattr("timeout", timeout.unwrap_or(&none))
}

#[pyfunction(
    name = "__init__",
    signature = (
        error,
        *,
        trigger_dag_id,
        dag_run_id,
        conf,
        logical_date=None,
        run_after=None,
        reset_dag_run,
        skip_when_already_exists,
        wait_for_completion,
        allowed_states,
        failed_states,
        poke_interval,
        deferrable,
        note=None,
    )
)]
fn _dag_run_trigger_init<'py>(
    error: &Bound<'py, PyAny>,
    trigger_dag_id: &Bound<'py, PyAny>,
    dag_run_id: &Bound<'py, PyAny>,
    conf: &Bound<'py, PyAny>,
    logical_date: Option<&Bound<'py, PyAny>>,
    run_after: Option<&Bound<'py, PyAny>>,
    reset_dag_run: &Bound<'py, PyAny>,
    skip_when_already_exists: &Bound<'py, PyAny>,
    wait_for_completion: &Bound<'py, PyAny>,
    allowed_states: &Bound<'py, PyAny>,
    failed_states: &Bound<'py, PyAny>,
    poke_interval: &Bound<'py, PyAny>,
    deferrable: &Bound<'py, PyAny>,
    note: Option<&Bound<'py, PyAny>>,
) -> PyResult<()> {
    let py = error.py();
    let none = py.None().into_bound(py);
    init_base(error, "DagRunTriggerException", ())?;
    error.setattr("trigger_dag_id", trigger_dag_id)?;
    error.setattr("dag_run_id", dag_run_id)?;
    error.setattr("conf", conf)?;
    error.setattr("logical_date", logical_date.unwrap_or(&none))?;
    error.setattr("run_after", run_after.unwrap_or(&none))?;
    error.setattr("reset_dag_run", reset_dag_run)?;
    error.setattr("skip_when_already_exists", skip_when_already_exists)?;
    error.setattr("wait_for_completion", wait_for_completion)?;
    error.setattr("allowed_states", allowed_states)?;
    error.setattr("failed_states", failed_states)?;
    error.setattr("poke_interval", poke_interval)?;
    error.setattr("deferrable", deferrable)?;
    error.setattr("note", note.unwrap_or(&none))
}

#[pyfunction(name = "__init__", signature = (error, *, tasks))]
fn _downstream_tasks_skipped_init<'py>(
    error: &Bound<'py, PyAny>,
    tasks: &Bound<'py, PyAny>,
) -> PyResult<()> {
    init_base(error, "DownstreamTasksSkipped", ())?;
    error.setattr("tasks", tasks)
}

#[pyfunction(name = "__init__")]
fn _xcom_not_found_init<'py>(
    error: &Bound<'py, PyAny>,
    dag_id: &Bound<'py, PyAny>,
    task_id: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
) -> PyResult<()> {
    init_base(error, "XComNotFound", ())?;
    error.setattr("dag_id", dag_id)?;
    error.setattr("task_id", task_id)?;
    error.setattr("key", key)
}

#[pyfunction(name = "__init__")]
fn _task_already_in_group_init<'py>(
    error: &Bound<'py, PyAny>,
    task_id: &Bound<'py, PyAny>,
    existing_group_id: &Bound<'py, PyAny>,
    new_group_id: &Bound<'py, PyAny>,
) -> PyResult<()> {
    init_base(
        error,
        "TaskAlreadyInTaskGroup",
        (task_id.clone(), new_group_id.clone()),
    )?;
    error.setattr("task_id", task_id)?;
    error.setattr("existing_group_id", existing_group_id)?;
    error.setattr("new_group_id", new_group_id)
}

// Native functions do not implement the descriptor protocol for instance methods.
#[pyclass(module = "airflow.sdk.exceptions")]
struct ExceptionMethod {
    function: Py<PyCFunction>,
}

#[pymethods]
impl ExceptionMethod {
    fn __get__<'py>(
        &self,
        py: Python<'py>,
        instance: Option<&Bound<'py, PyAny>>,
        _owner: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let function = self.function.bind(py);
        match instance {
            Some(instance) => py
                .import("types")?
                .getattr("MethodType")?
                .call1((function, instance)),
            None => Ok(function.as_any().clone()),
        }
    }
}

fn exception_method(function: Bound<'_, PyCFunction>) -> PyResult<Bound<'_, ExceptionMethod>> {
    let py = function.py();
    Bound::new(
        py,
        ExceptionMethod {
            function: function.unbind(),
        },
    )
}

fn add_exception<'py>(
    module: &Bound<'py, PyModule>,
    name: &str,
    bases: Vec<Bound<'py, PyAny>>,
    doc: &str,
    namespace: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__doc__", doc)?;
    let bases = PyTuple::new(module.py(), bases)?;
    let class = module
        .py()
        .get_type::<PyType>()
        .call1((name, bases, namespace))?;
    module.add(name, &class)?;
    Ok(class)
}

fn annotations(namespace: &Bound<'_, PyDict>, entries: &[(&str, &str)]) -> PyResult<()> {
    let annotations = PyDict::new(namespace.py());
    for (name, value) in entries {
        annotations.set_item(*name, *value)?;
    }
    namespace.set_item("__annotations__", annotations)
}

// Stock Airflow loads configuration while its exception imports are still pending.
pub(super) fn config_exception(py: Python<'_>) -> PyResult<&Bound<'_, PyType>> {
    static ERROR: PyOnceLock<Py<PyType>> = PyOnceLock::new();
    Ok(ERROR
        .get_or_try_init(py, || {
            PyErr::new_type(
                py,
                c"airflow.sdk.exceptions.AirflowConfigException",
                Some(c"Raise when there is a configuration problem."),
                None,
                None,
            )
        })?
        .bind(py))
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.add("AirflowConfigException", config_exception(py)?)?;

    let exception = py.get_type::<PyException>().into_any();
    let base_exception = py.get_type::<PyBaseException>().into_any();
    let type_error = py.get_type::<PyTypeError>().into_any();
    let value_error = py.get_type::<PyValueError>().into_any();
    let key_error = py.get_type::<PyKeyError>().into_any();
    let permission_error = py.get_type::<PyPermissionError>().into_any();
    let deprecation_warning = py.get_type::<PyDeprecationWarning>().into_any();

    let http_status = py.import("http")?.getattr("HTTPStatus")?;
    let internal_server_error = http_status.getattr("INTERNAL_SERVER_ERROR")?;
    let not_found_status = http_status.getattr("NOT_FOUND")?;

    macro_rules! method {
        ($namespace:expr, $name:literal, $function:ident) => {
            $namespace.set_item(
                $name,
                exception_method(wrap_pyfunction!($function, module)?)?,
            )?
        };
    }

    let namespace = PyDict::new(py);
    namespace.set_item("status_code", internal_server_error.clone())?;
    method!(namespace, "serialize", _base_serialize);
    let airflow_exception = add_exception(
        module,
        "AirflowException",
        vec![exception.clone()],
        "Base class for all Airflow's errors.\n\nEach custom exception should be derived from this class.",
        &namespace,
    )?;

    add_exception(
        module,
        "AirflowOptionalProviderFeatureException",
        vec![airflow_exception.clone()],
        "Raise by providers when imports are missing for optional provider features.",
        &PyDict::new(py),
    )?;

    let namespace = PyDict::new(py);
    namespace.set_item("status_code", not_found_status.clone())?;
    add_exception(
        module,
        "AirflowNotFoundException",
        vec![airflow_exception.clone()],
        "Raise when the requested object/resource is not available in the system.",
        &namespace,
    )?;

    add_exception(
        module,
        "AirflowSecretsBackendAccessDenied",
        vec![permission_error],
        "Authoritative deny from a secrets backend; dispatcher must NOT fall through.\n\nDistinct from a generic ``PermissionError`` (e.g. an incidental filesystem\n``OSError``-family raise from inside an unrelated backend) so the\nsecrets-backend dispatcher loops can re-raise only this signal and keep\ntreating other exceptions as \"try the next backend\".",
        &PyDict::new(py),
    )?;

    add_exception(
        module,
        "AirflowDagCycleException",
        vec![airflow_exception.clone()],
        "Raise when there is a cycle in Dag definition.",
        &PyDict::new(py),
    )?;

    let namespace = PyDict::new(py);
    method!(namespace, "__init__", _runtime_error_init);
    add_exception(
        module,
        "AirflowRuntimeError",
        vec![exception.clone()],
        "Generic Airflow error raised by runtime functions.",
        &namespace,
    )?;

    add_exception(
        module,
        "AirflowTimetableInvalid",
        vec![airflow_exception.clone()],
        "Raise when a DAG has an invalid timetable.",
        &PyDict::new(py),
    )?;

    let members = PyDict::new(py);
    for name in [
        "CONNECTION_NOT_FOUND",
        "VARIABLE_NOT_FOUND",
        "XCOM_NOT_FOUND",
        "ASSET_NOT_FOUND",
        "TASK_STORE_NOT_FOUND",
        "ASSET_STORE_NOT_FOUND",
        "DAGRUN_ALREADY_EXISTS",
        "PERMISSION_DENIED",
        "GENERIC_ERROR",
        "API_SERVER_ERROR",
    ] {
        members.set_item(name, name)?;
    }
    let kwargs = PyDict::new(py);
    kwargs.set_item("module", MODULE_PATH)?;
    let error_type = py
        .import("enum")?
        .getattr("Enum")?
        .call(("ErrorType", members), Some(&kwargs))?;
    error_type.setattr("__doc__", "Error types used in the API client.")?;
    module.add("ErrorType", error_type)?;

    let namespace = PyDict::new(py);
    method!(namespace, "__str__", _missing_mapping_str);
    add_exception(
        module,
        "XComForMappingNotPushed",
        vec![type_error.clone()],
        "Raise when a mapped downstream's dependency fails to push XCom for task mapping.",
        &namespace,
    )?;

    let namespace = PyDict::new(py);
    method!(namespace, "__init__", _unmappable_init);
    method!(namespace, "__str__", _unmappable_str);
    add_exception(
        module,
        "UnmappableXComTypePushed",
        vec![type_error],
        "Raise when an unmappable type is pushed as a mapped downstream's dependency.",
        &namespace,
    )?;

    let airflow_fail_exception = add_exception(
        module,
        "AirflowFailException",
        vec![airflow_exception.clone()],
        "Raise when the task should be failed without retrying.",
        &PyDict::new(py),
    )?;

    let namespace = PyDict::new(py);
    annotations(&namespace, &[("main_message", "str")])?;
    method!(namespace, "__init__", _inactive_assets_init);
    namespace.set_item(
        "_render_asset_key",
        py.import("builtins")?
            .getattr("staticmethod")?
            .call1((wrap_pyfunction!(_render_asset_key, module)?,))?,
    )?;
    method!(namespace, "__str__", _inactive_assets_error);
    namespace.set_item(
        "inactive_assets_message",
        py.import("builtins")?
            .getattr("property")?
            .call1((wrap_pyfunction!(_inactive_assets_message, module)?,))?,
    )?;
    let inactive_asset_base = add_exception(
        module,
        "_AirflowExecuteWithInactiveAssetExecption",
        vec![airflow_fail_exception],
        "",
        &namespace,
    )?;

    let namespace = PyDict::new(py);
    namespace.set_item(
        "main_message",
        "Task has the following inactive assets in its inlets or outlets",
    )?;
    add_exception(
        module,
        "AirflowInactiveAssetInInletOrOutletException",
        vec![inactive_asset_base],
        "Raise when the task is executed with inactive assets in its inlet or outlet.",
        &namespace,
    )?;

    let namespace = PyDict::new(py);
    method!(namespace, "__init__", _reschedule_init);
    method!(namespace, "serialize", _reschedule_serialize);
    add_exception(
        module,
        "AirflowRescheduleException",
        vec![airflow_exception.clone()],
        "Raise when the task should be re-scheduled at a later time.\n\n:param reschedule_date: The date when the task should be rescheduled",
        &namespace,
    )?;

    add_exception(
        module,
        "AirflowSensorTimeout",
        vec![airflow_exception.clone()],
        "Raise when there is a timeout on sensor polling.",
        &PyDict::new(py),
    )?;

    add_exception(
        module,
        "AirflowSkipException",
        vec![airflow_exception.clone()],
        "Raise when the task should be skipped.",
        &PyDict::new(py),
    )?;

    add_exception(
        module,
        "AirflowTaskTerminated",
        vec![base_exception.clone()],
        "Raise when the task execution is terminated.",
        &PyDict::new(py),
    )?;

    add_exception(
        module,
        "AirflowTaskTimeout",
        vec![base_exception.clone()],
        "Raise when the task execution times-out.",
        &PyDict::new(py),
    )?;

    let namespace = PyDict::new(py);
    method!(namespace, "__init__", _deferred_init);
    method!(namespace, "serialize", _deferred_serialize);
    method!(namespace, "__repr__", _deferred_repr);
    add_exception(
        module,
        "TaskDeferred",
        vec![base_exception.clone()],
        "Signal an operator moving to deferred state.\n\nSpecial exception raised to signal that the operator it was raised from\nwishes to defer until a trigger fires. Triggers can send execution back to task or end the task instance\ndirectly. If the trigger should end the task instance itself, ``method_name`` does not matter,\nand can be None; otherwise, provide the name of the method that should be used when\nresuming execution in the task.",
        &namespace,
    )?;

    let namespace = PyDict::new(py);
    method!(namespace, "__init__", _awaiting_input_init);
    method!(namespace, "serialize", _awaiting_input_serialize);
    method!(namespace, "__repr__", _awaiting_input_repr);
    add_exception(
        module,
        "TaskAwaitingInput",
        vec![base_exception],
        "Signal an operator parking the task in awaiting_input state (Human-in-the-loop).\n\nRaised to signal that the operator wishes to pause until external human input arrives,\nWITHOUT creating a trigger or involving the triggerer. Resumption is driven by the Core API\nresponse handler (or the scheduler timeout sweep) flipping the task instance back to SCHEDULED\nwith ``next_method`` / ``next_kwargs`` intact, after which the worker calls\n``resume_execution(method_name, kwargs)``.\n\nSubclasses ``BaseException`` (like ``TaskDeferred``) so that a user ``except Exception`` in\n``execute()`` cannot accidentally swallow the park signal.",
        &namespace,
    )?;

    add_exception(
        module,
        "TaskDeferralError",
        vec![airflow_exception.clone()],
        "Raised when a task failed during deferral for some reason.",
        &PyDict::new(py),
    )?;

    add_exception(
        module,
        "TaskDeferralTimeout",
        vec![airflow_exception.clone()],
        "Raise when there is a timeout on the deferral.",
        &PyDict::new(py),
    )?;

    let namespace = PyDict::new(py);
    method!(namespace, "__init__", _dag_run_trigger_init);
    add_exception(
        module,
        "DagRunTriggerException",
        vec![airflow_exception.clone()],
        "Signal by an operator to trigger a specific Dag Run of a dag.\n\nSpecial exception raised to signal that the operator it was raised from wishes to trigger\na specific Dag Run of a dag. This is used in the ``TriggerDagRunOperator``.",
        &namespace,
    )?;

    let namespace = PyDict::new(py);
    method!(namespace, "__init__", _downstream_tasks_skipped_init);
    add_exception(
        module,
        "DownstreamTasksSkipped",
        vec![airflow_exception.clone()],
        "Signal by an operator to skip its downstream tasks.\n\nSpecial exception raised to signal that the operator it was raised from wishes to skip\ndownstream tasks. This is used in the ShortCircuitOperator.\n\n:param tasks: List of task_ids to skip or a list of tuples with task_id and map_index to skip.",
        &namespace,
    )?;

    let namespace = PyDict::new(py);
    method!(namespace, "__init__", _xcom_not_found_init);
    method!(namespace, "__str__", _xcom_not_found);
    method!(namespace, "serialize", _xcom_not_found_serialize);
    add_exception(
        module,
        "XComNotFound",
        vec![airflow_exception.clone()],
        "Raise when an XCom reference is being resolved against a non-existent XCom.",
        &namespace,
    )?;

    add_exception(
        module,
        "ParamValidationError",
        vec![airflow_exception.clone(), value_error],
        "Raise when DAG params is invalid.",
        &PyDict::new(py),
    )?;

    add_exception(
        module,
        "DuplicateTaskIdFound",
        vec![airflow_exception.clone()],
        "Raise when a Task with duplicate task_id is defined in the same DAG.",
        &PyDict::new(py),
    )?;

    let namespace = PyDict::new(py);
    method!(namespace, "__init__", _task_already_in_group_init);
    method!(namespace, "__str__", _task_in_group);
    add_exception(
        module,
        "TaskAlreadyInTaskGroup",
        vec![airflow_exception.clone()],
        "Raise when a Task cannot be added to a TaskGroup since it already belongs to another TaskGroup.",
        &namespace,
    )?;

    let task_not_found = add_exception(
        module,
        "TaskNotFound",
        vec![airflow_exception.clone()],
        "Raise when a Task is not available in the system.",
        &PyDict::new(py),
    )?;

    let namespace = PyDict::new(py);
    method!(namespace, "__str__", _node_not_found_str);
    add_exception(
        module,
        "NodeNotFound",
        vec![task_not_found, key_error],
        "Raise when attempting to access an invalid node (task or task group) using [] notation.",
        &namespace,
    )?;

    add_exception(
        module,
        "TaskAlreadyRunningError",
        vec![airflow_exception.clone()],
        "Raised when a task is already running on another worker.",
        &PyDict::new(py),
    )?;

    let trigger_rule = py.import("airflow.sdk")?.getattr("TriggerRule")?;
    let namespace = PyDict::new(py);
    namespace.set_item(
        "_allowed_rules",
        PyTuple::new(
            py,
            [
                trigger_rule.getattr("ALL_SUCCESS")?,
                trigger_rule.getattr("ALL_DONE_SETUP_SUCCESS")?,
            ],
        )?,
    )?;
    namespace.set_item(
        "check",
        py.import("builtins")?
            .getattr("classmethod")?
            .call1((wrap_pyfunction!(_fail_fast_check, module)?,))?,
    )?;
    method!(namespace, "__str__", _fail_fast_str);
    add_exception(
        module,
        "FailFastDagInvalidTriggerRule",
        vec![airflow_exception.clone()],
        "Raise when a dag has 'fail_fast' enabled yet has a non-default trigger rule.",
        &namespace,
    )?;

    let namespace = PyDict::new(py);
    annotations(&namespace, &[("deprecated_since", "str | None")])?;
    namespace.set_item("deprecated_since", py.None())?;
    add_exception(
        module,
        "RemovedInAirflow4Warning",
        vec![deprecation_warning.clone()],
        "Issued for usage of deprecated features that will be removed in Airflow4.\n\nIndicates the airflow version that started raising this deprecation warning",
        &namespace,
    )?;

    add_exception(
        module,
        "TaskGroupCycleDeprecationWarning",
        vec![deprecation_warning],
        "Issued for Dags whose TaskGroups depend on each other in a cycle; Airflow 3.5 will reject them.",
        &PyDict::new(py),
    )?;

    Ok(())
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
