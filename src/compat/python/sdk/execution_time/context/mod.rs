use pyo3::exceptions::{PyAttributeError, PyIndexError, PyKeyError, PyRuntimeError, PyTypeError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PySet, PyString};

mod events;
mod store;

pub const MODULE_PATH: &str = "airflow.sdk.execution_time.context";
const COMMS: &str = "airflow.sdk.execution_time.comms";
const RUNNER: &str = "airflow.sdk.execution_time.task_runner";
const EXCEPTIONS: &str = "airflow.sdk.exceptions";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

fn fields<'py, const N: usize>(
    py: Python<'py>,
    values: [(&str, Bound<'py, PyAny>); N],
) -> PyResult<Bound<'py, PyDict>> {
    let kwargs = PyDict::new(py);
    for (key, value) in values {
        kwargs.set_item(key, value)?;
    }
    Ok(kwargs)
}

fn object<'py>(py: Python<'py>, module: &str, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import(module)?.getattr(name)
}

fn logger(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    object(py, MODULE_PATH, "log")
}

fn message<'py>(name: &str, kwargs: &Bound<'py, PyDict>) -> PyResult<Bound<'py, PyAny>> {
    object(kwargs.py(), COMMS, name)?.call((), Some(kwargs))
}

fn supervisor(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    object(py, RUNNER, "SUPERVISOR_COMMS")
}

fn request<'py>(name: &str, kwargs: &Bound<'py, PyDict>) -> PyResult<Bound<'py, PyAny>> {
    supervisor(kwargs.py())?.call_method1("send", (message(name, kwargs)?,))
}

fn response_error(response: &Bound<'_, PyAny>) -> PyResult<Option<PyErr>> {
    let py = response.py();
    if response.is_instance(&object(py, COMMS, "ErrorResponse")?)? {
        return Ok(Some(PyErr::from_value(
            object(py, EXCEPTIONS, "AirflowRuntimeError")?.call1((response,))?,
        )));
    }
    Ok(None)
}

fn checked(response: Bound<'_, PyAny>) -> PyResult<Bound<'_, PyAny>> {
    match response_error(&response)? {
        Some(error) => Err(error),
        None => Ok(response),
    }
}

fn missing(error: &PyErr, py: Python<'_>, reason: &str) -> PyResult<bool> {
    Ok(
        error.matches(py, object(py, EXCEPTIONS, "AirflowRuntimeError")?)?
            && error
                .value(py)
                .getattr("error")?
                .getattr("error")?
                .eq(object(py, EXCEPTIONS, "ErrorType")?.getattr(reason)?)?,
    )
}

fn dump<'py>(response: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let py = response.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("exclude", PySet::new(py, ["type"])?)?;
    Ok(response
        .call_method("model_dump", (), Some(&kwargs))?
        .cast_into()?)
}

fn stack(py: Python<'_>) -> PyResult<Bound<'_, PyList>> {
    Ok(object(
        py,
        "airflow.sdk.definitions._internal.contextmanager",
        "_CURRENT_CONTEXT",
    )?
    .cast_into()?)
}

pub(crate) fn current(py: Python<'_>) -> PyResult<Py<PyAny>> {
    let stack = stack(py)?;
    let index = stack.len().checked_sub(1).ok_or_else(|| PyRuntimeError::new_err(
        "Current context was requested but no context was found! Are you running within an Airflow task?"
    ))?;
    Ok(stack.get_item(index)?.unbind())
}

#[pyclass(module = "airflow.sdk.execution_time.context")]
struct ContextScope {
    context: Py<PyAny>,
    entered: bool,
}

#[pymethods]
impl ContextScope {
    fn __enter__(&mut self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        if self.entered {
            return Err(PyRuntimeError::new_err("Context scope already entered"));
        }
        stack(py)?.append(&self.context)?;
        self.entered = true;
        Ok(self.context.clone_ref(py))
    }

    fn __exit__(
        &mut self,
        py: Python<'_>,
        _ty: &Bound<'_, PyAny>,
        _value: &Bound<'_, PyAny>,
        _traceback: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let popped = stack(py)?.call_method0("pop")?;
        self.entered = false;
        if !popped.eq(&self.context)? {
            let kwargs = fields(
                py,
                [("expected", self.context.bind(py).clone()), ("got", popped)],
            )?;
            logger(py)?.call_method(
                "warning",
                ("Current context is not equal to the state at context stack.",),
                Some(&kwargs),
            )?;
        }
        Ok(())
    }
}

#[pyfunction]
fn set_current_context(context: Py<PyAny>) -> ContextScope {
    ContextScope {
        context,
        entered: false,
    }
}

#[pyfunction]
fn _process_connection_result_conn(response: Bound<'_, PyAny>) -> PyResult<Bound<'_, PyAny>> {
    let response = checked(response)?;
    crate::compat::python::sdk::definitions::connection::from_result(&response)
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass)]
struct ConnectionAccessor;

#[pymethods]
impl ConnectionAccessor {
    #[new]
    fn new() -> Self {
        Self
    }

    fn __getattr__<'py>(&self, conn_id: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        object(
            conn_id.py(),
            crate::compat::python::sdk::definitions::connection::MODULE_PATH,
            "Connection",
        )?
        .call_method1("get", (conn_id,))
    }

    #[pyo3(signature = (conn_id, default_conn=None))]
    fn get<'py>(
        &self,
        conn_id: Bound<'py, PyAny>,
        default_conn: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = conn_id.py();
        match self.__getattr__(conn_id) {
            Err(error)
                if error.matches(py, object(py, EXCEPTIONS, "AirflowNotFoundException")?)?
                    || missing(&error, py, "CONNECTION_NOT_FOUND")? =>
            {
                Ok(default_conn.unwrap_or_else(|| py.None().into_bound(py)))
            }
            result => result,
        }
    }

    fn __repr__(&self) -> &str {
        "<ConnectionAccessor (dynamic access)>"
    }
    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other.is_instance_of::<Self>()
    }
    fn __hash__(&self, py: Python<'_>) -> PyResult<isize> {
        PyString::new(py, "ConnectionAccessor").hash()
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass)]
struct VariableAccessor {
    deserialize_json: bool,
}

#[pymethods]
impl VariableAccessor {
    #[new]
    fn new(deserialize_json: bool) -> Self {
        Self { deserialize_json }
    }

    fn __getattr__<'py>(&self, key: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        crate::compat::python::sdk::definitions::variable::context_get(key, self.deserialize_json)
    }

    #[pyo3(signature = (key, default=AccessorDefault(None)), text_signature = "(self, key, default=...)")]
    fn get<'py>(
        &self,
        key: Bound<'py, PyAny>,
        default: AccessorDefault<'py>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = key.py();
        match self.__getattr__(key) {
            Err(error) if missing(&error, py, "VARIABLE_NOT_FOUND")? => match default.0 {
                Some(default) => Ok(default),
                None => object(py, "airflow.sdk.definitions._internal.types", "NOTSET"),
            },
            result => result,
        }
    }

    fn __repr__(&self) -> &str {
        "<VariableAccessor (dynamic access)>"
    }
    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other.is_instance_of::<Self>()
    }
    fn __hash__(&self, py: Python<'_>) -> PyResult<isize> {
        PyString::new(py, "VariableAccessor").hash()
    }
}

struct AccessorDefault<'py>(Option<Bound<'py, PyAny>>);

impl<'a, 'py> FromPyObject<'a, 'py> for AccessorDefault<'py> {
    type Error = PyErr;

    fn extract(value: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
        Ok(Self(Some(value.to_owned())))
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass)]
struct MacrosAccessor {
    team_name: Option<String>,
    multi_team: bool,
}

#[pymethods]
impl MacrosAccessor {
    #[new]
    #[pyo3(signature = (team_name=None, multi_team=false))]
    fn new(team_name: Option<String>, multi_team: bool) -> Self {
        Self {
            team_name,
            multi_team,
        }
    }

    fn __getattr__<'py>(&self, py: Python<'py>, item: &str) -> PyResult<Bound<'py, PyAny>> {
        if self.multi_team {
            let teams =
                object(py, "airflow.sdk.plugins_manager", "get_macro_plugin_teams")?.call0()?;
            let team = teams
                .call_method1("get", (item,))?
                .extract::<Option<String>>()?;
            if team.is_some() && team != self.team_name {
                return Err(PyAttributeError::new_err(format!(
                    "Macros of plugin {item:?} belong to team {:?} and are not available to this task.",
                    team.unwrap_or_default()
                )));
            }
        }
        py.import("airflow.sdk.execution_time.macros")?
            .getattr(item)
    }

    fn __repr__(&self) -> &str {
        "<MacrosAccessor (dynamic access to macros)>"
    }
    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other.is_instance_of::<Self>()
    }
    fn __hash__(&self, py: Python<'_>) -> PyResult<isize> {
        PyString::new(py, "MacrosAccessor").hash()
    }
}

#[pyfunction]
fn context_get_outlet_events(context: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    match context.get_item("outlet_events") {
        Ok(events) => Ok(events.unbind()),
        Err(error) if error.is_instance_of::<PyKeyError>(context.py()) => {
            let events = object(context.py(), MODULE_PATH, "OutletEventAccessors")?.call0()?;
            context.set_item("outlet_events", &events)?;
            Ok(events.unbind())
        }
        Err(error) => Err(error),
    }
}

#[pyfunction]
fn context_update_for_unmapped(
    context: &Bound<'_, PyAny>,
    task: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let py = context.py();
    context.set_item("task", task)?;
    context.get_item("ti")?.setattr("task", task)?;
    let options = PyDict::new(py);
    options.set_item("suppress_exception", false)?;
    let params = object(py, "airflow.sdk.definitions.param", "process_params")?.call(
        (
            context.get_item("dag")?,
            task,
            context.get_item("dag_run")?.getattr("conf")?,
        ),
        Some(&options),
    )?;
    context.set_item("params", params)
}

const ENV_FIELDS: [(&str, &str, &str); 8] = [
    ("task", "email", "DAG_EMAIL"),
    ("task", "owner", "DAG_OWNER"),
    ("task_instance", "dag_id", "DAG_ID"),
    ("task_instance", "task_id", "TASK_ID"),
    ("dag_run", "logical_date", "LOGICAL_DATE"),
    ("task_instance", "try_number", "TRY_NUMBER"),
    ("dag_run", "run_id", "DAG_RUN_ID"),
    ("dag_run", "team_name", "TEAM_NAME"),
];

#[pyfunction(signature = (context, in_env_var_format=false))]
fn context_to_airflow_vars<'py>(
    context: &Bound<'py, PyAny>,
    in_env_var_format: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let py = context.py();
    let result = PyDict::new(py);
    let extra = object(py, "airflow.settings", "get_airflow_context_vars")?.call1((context,))?;
    for entry in extra.call_method0("items")?.try_iter()? {
        let (key, value): (Bound<'_, PyAny>, Bound<'_, PyAny>) = entry?.extract()?;
        let key = key
            .extract::<String>()
            .map_err(|_| PyTypeError::new_err(format!("key <{key}> must be string")))?;
        if !value.is_instance_of::<PyString>() {
            return Err(PyTypeError::new_err(format!(
                "value of key <{key}> must be string, not {}",
                value.get_type()
            )));
        }
        let key = if in_env_var_format && !key.starts_with("AIRFLOW_CTX_") {
            format!("AIRFLOW_CTX_{}", key.to_uppercase())
        } else if !key.starts_with("airflow.ctx.") {
            format!("airflow.ctx.{key}")
        } else {
            key
        };
        result.set_item(key, value)?;
    }

    let datetime = object(py, "datetime", "datetime")?;
    let mapping = object(py, MODULE_PATH, "AIRFLOW_VAR_NAME_FORMAT_MAPPING")?;
    for (subject, name, field) in ENV_FIELDS {
        let subject = context.call_method1("get", (subject,))?;
        let Some(value) = subject.getattr_opt(name)? else {
            continue;
        };
        if !subject.is_truthy()? || !value.is_truthy()? {
            continue;
        }
        let value = if value.is_instance_of::<PyString>() {
            value
        } else if value.is_instance(&datetime)? {
            value.call_method0("isoformat")?
        } else if value.is_instance_of::<PyList>() {
            PyString::new(py, ",").call_method1("join", (value,))?
        } else {
            value.str()?.into_any()
        };
        let format = if in_env_var_format {
            "env_var_format"
        } else {
            "default"
        };
        result.set_item(
            mapping
                .get_item(format!("AIRFLOW_CONTEXT_{field}"))?
                .get_item(format)?,
            value,
        )?;
    }
    Ok(result)
}

#[pyfunction]
fn get_previous_dagrun_success(ti_id: Bound<'_, PyAny>) -> PyResult<Bound<'_, PyAny>> {
    let py = ti_id.py();
    let response = checked(request(
        "GetPrevSuccessfulDagRun",
        &fields(py, [("ti_id", ti_id)])?,
    )?)?;
    object(py, COMMS, "PrevSuccessfulDagRunResponse")?.call((), Some(&dump(&response)?))
}

fn add_cached(
    module: &Bound<'_, PyModule>,
    function: Bound<'_, pyo3::types::PyCFunction>,
) -> PyResult<()> {
    module.setattr(
        function.getattr("__name__")?.cast_into::<PyString>()?,
        object(module.py(), "functools", "cache")?.call1((function,))?,
    )
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("default", py.None())?;
    module.add(
        "_preset_connections",
        object(py, "contextvars", "ContextVar")?.call(("_preset_connections",), Some(&kwargs))?,
    )?;
    kwargs.clear();
    kwargs.set_item("logger_name", "task")?;
    module.add(
        "log",
        object(py, "structlog", "get_logger")?.call((), Some(&kwargs))?,
    )?;
    module.add(
        "NEVER_EXPIRE",
        object(py, "datetime", "timedelta")?.getattr("max")?,
    )?;
    let mapping = PyDict::new(py);
    for (_, _, field) in ENV_FIELDS {
        let formats = PyDict::new(py);
        formats.set_item(
            "default",
            format!("airflow.ctx.{}", field.to_ascii_lowercase()),
        )?;
        formats.set_item("env_var_format", format!("AIRFLOW_CTX_{field}"))?;
        mapping.set_item(format!("AIRFLOW_CONTEXT_{field}"), formats)?;
    }
    module.add("DEFAULT_FORMAT_PREFIX", "airflow.ctx.")?;
    module.add("ENV_VAR_FORMAT_PREFIX", "AIRFLOW_CTX_")?;
    module.add("AIRFLOW_VAR_NAME_FORMAT_MAPPING", mapping)?;
    for function in [
        wrap_pyfunction!(set_current_context, module)?,
        wrap_pyfunction!(context_update_for_unmapped, module)?,
        wrap_pyfunction!(context_to_airflow_vars, module)?,
        wrap_pyfunction!(context_get_outlet_events, module)?,
        wrap_pyfunction!(_process_connection_result_conn, module)?,
    ] {
        module.add_function(function)?;
    }
    add_cached(
        module,
        wrap_pyfunction!(get_previous_dagrun_success, module)?,
    )?;
    module.add_class::<ConnectionAccessor>()?;
    module.add_class::<VariableAccessor>()?;
    module.add_class::<MacrosAccessor>()?;
    events::register(module)?;
    crate::compat::python::sdk::definitions::connection::register_context_lookup(module)?;
    crate::compat::python::sdk::definitions::variable::register_context_lookup(module)?;
    store::register(module)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    MODULE
        .get_or_try_init(py, || {
            let module = PyModule::new(py, MODULE_PATH)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            Ok(module.unbind())
        })
        .map(|module| module.bind(py).clone())
}
