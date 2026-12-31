use crate::compat::async_support::{
    AsyncMethods, AsyncStep, Operation, OperationCall, later, run_async, run_sync,
};
use pyo3::PyTypeInfo;
use pyo3::exceptions::{
    PyAttributeError, PyImportError, PyIndexError, PyKeyError, PyRuntimeError, PyTypeError,
    PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyInt, PyList, PySet, PyString, PyType};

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

pub(crate) fn stack(py: Python<'_>) -> PyResult<Bound<'_, PyList>> {
    Ok(object(py, MODULE_PATH, "_CURRENT_CONTEXT")?.cast_into()?)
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
            let extra = fields(
                py,
                [("expected", self.context.bind(py).clone()), ("got", popped)],
            )?;
            let kwargs = PyDict::new(py);
            kwargs.set_item("extra", extra)?;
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
                None => object(py, "airflow.sdk.definitions.param", "NOTSET"),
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
        if item == "ds_add" {
            return Ok(wrap_pyfunction!(super::macros::ds_add, py)?.into_any());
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
    let extra = crate::compat::python::policies::collection_hooks(py)?.call_method(
        "get_airflow_context_vars",
        (),
        Some(&fields(py, [("context", context.clone())])?),
    )?;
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
    module.add("_CURRENT_CONTEXT", PyList::empty(py))?;
    module.add("log", crate::compat::logging::task_logger(py)?)?;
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
    register_events(module)?;
    crate::compat::python::sdk::definitions::connection::register_context_lookup(module)?;
    crate::compat::python::sdk::definitions::variable::register_context_lookup(module)?;
    register_store(module)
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

const ASSET: &str = crate::compat::python::sdk::definitions::asset::MODULE_PATH;

fn asset_type<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    object(py, ASSET, name)
}

fn is_asset(value: &Bound<'_, PyAny>, name: &str) -> PyResult<bool> {
    value.is_instance(&asset_type(value.py(), name)?)
}

fn asset_key<'py>(asset: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    asset_type(asset.py(), "AssetUniqueKey")?.call_method1("from_asset", (asset,))
}

fn alias_key<'py>(alias: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    asset_type(alias.py(), "AssetAliasUniqueKey")?.call_method1("from_asset_alias", (alias,))
}

fn asset_from_ref<'py>(reference: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = reference.py();
    let (field, request_type) = if is_asset(reference, "AssetNameRef")? {
        ("name", "GetAssetByName")
    } else if is_asset(reference, "AssetUriRef")? {
        ("uri", "GetAssetByUri")
    } else {
        return Err(PyTypeError::new_err(format!(
            "Unimplemented asset ref: {}",
            reference.get_type()
        )));
    };
    let response = checked(request(
        request_type,
        &fields(py, [(field, reference.getattr(field)?)])?,
    )?)?;
    asset_type(py, "Asset")?.call((), Some(&dump(&response)?))
}

fn resolve<'py>(reference: &Bound<'py, PyAny>) -> PyResult<(Bound<'py, PyAny>, Bound<'py, PyAny>)> {
    let py = reference.py();
    let cache = object(py, MODULE_PATH, "_asset_ref_cache")?.cast_into::<PyDict>()?;
    if let Some(entry) = cache.get_item(reference)? {
        return entry.extract();
    }
    let asset = asset_from_ref(reference)?;
    let key = asset_key(&asset)?;
    let extra = asset.getattr("extra")?;
    for (class, field) in [("AssetNameRef", "name"), ("AssetUriRef", "uri")] {
        let reference = asset_type(py, class)?
            .call((), Some(&fields(py, [(field, asset.getattr(field)?)])?))?;
        cache.set_item(reference, (&key, &extra))?;
    }
    Ok((key, extra))
}

fn lookup_key<'py>(key: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    if is_asset(key, "Asset")? {
        asset_key(key)
    } else if is_asset(key, "AssetAlias")? {
        alias_key(key)
    } else if is_asset(key, "AssetRef")? {
        resolve(key).map(|(key, _)| key)
    } else {
        Err(PyTypeError::new_err(format!(
            "Key should be either an asset or an asset alias, not {}",
            key.get_type()
        )))
    }
}

fn by_asset<'py>(
    slf: &Bound<'py, PyAny>,
    name: Option<Bound<'py, PyAny>>,
    uri: Option<Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let kwargs = PyDict::new(py);
    for (field, value) in [("name", name), ("uri", uri)] {
        if let Some(value) = value
            && value.is_truthy()?
        {
            kwargs.set_item(field, value)?;
        }
    }
    let asset = asset_type(py, "Asset")?;
    let key = match kwargs.len() {
        2 => asset.call((), Some(&kwargs))?,
        1 => asset.call_method("ref", (), Some(&kwargs))?,
        _ => return Err(PyValueError::new_err("name and uri cannot both be None")),
    };
    slf.get_item(key)
}

fn by_alias<'py>(slf: &Bound<'py, PyAny>, name: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    slf.get_item(asset_type(py, "AssetAlias")?.call((), Some(&fields(py, [("name", name)])?))?)
}

fn iter_assets<'py>(keys: &Bound<'py, PyDict>) -> PyResult<Bound<'py, PyAny>> {
    // Map lazily so converting a key follows the same timing as the upstream iterator.
    let convert = pyo3::types::PyCFunction::new_closure(keys.py(), None, None, |args, _| {
        let key = args.get_item(0)?;
        let method = if is_asset(&key, "AssetUniqueKey")? {
            "to_asset"
        } else {
            "to_asset_alias"
        };
        key.call_method0(method).map(Bound::unbind)
    })?;
    object(keys.py(), "builtins", "map")?.call1((convert, keys.try_iter()?))
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass)]
struct OutletEventAccessor {
    #[pyo3(get, set)]
    key: Py<PyAny>,
    #[pyo3(get, set)]
    extra: Py<PyAny>,
    #[pyo3(get, set)]
    asset_alias_events: Py<PyAny>,
    #[pyo3(get, set)]
    partition_keys: Py<PyAny>,
    #[pyo3(get, set, name = "_PARTITION_KEY_MAX_LENGTH")]
    _partition_key_max_length: usize,
}

#[pymethods]
impl OutletEventAccessor {
    #[new]
    #[allow(non_snake_case)]
    #[pyo3(signature = (key, extra=None, asset_alias_events=None, partition_keys=None, _PARTITION_KEY_MAX_LENGTH=250))]
    fn new(
        py: Python<'_>,
        key: Py<PyAny>,
        extra: Option<Py<PyAny>>,
        asset_alias_events: Option<Py<PyAny>>,
        partition_keys: Option<Py<PyAny>>,
        _PARTITION_KEY_MAX_LENGTH: usize,
    ) -> PyResult<Self> {
        Ok(Self {
            key,
            extra: extra.unwrap_or_else(|| PyDict::new(py).into_any().unbind()),
            asset_alias_events: asset_alias_events
                .unwrap_or_else(|| PyList::empty(py).into_any().unbind()),
            partition_keys: match partition_keys {
                Some(keys) => keys,
                None => PySet::empty(py)?.into_any().unbind(),
            },
            _partition_key_max_length: _PARTITION_KEY_MAX_LENGTH,
        })
    }

    fn add_partitions(&self, keys: Bound<'_, PyAny>) -> PyResult<()> {
        let py = keys.py();
        if is_asset(self.key.bind(py), "AssetAliasUniqueKey")? {
            return Err(PyTypeError::new_err(
                "add_partitions() is not supported on asset alias outlet events; partition keys can only be attached to a concrete asset.",
            ));
        }
        let keys = if keys.is_instance_of::<PyString>() {
            PyList::new(py, [keys])?
        } else {
            PyList::new(py, keys.try_iter()?.collect::<PyResult<Vec<_>>>()?)?
        };
        for key in &keys {
            if !key.call_method0("strip")?.is_truthy()? {
                return Err(PyValueError::new_err(format!(
                    "partition_key must not be empty or whitespace-only; got {}.",
                    key.repr()?
                )));
            }
            let len = key.len()?;
            if len > self._partition_key_max_length {
                return Err(PyValueError::new_err(format!(
                    "partition_key must be at most {} characters; got {len}.",
                    self._partition_key_max_length
                )));
            }
        }
        self.partition_keys
            .bind(py)
            .call_method1("update", (keys,))?;
        Ok(())
    }

    #[pyo3(signature = (asset, extra=None))]
    fn add(&self, asset: Bound<'_, PyAny>, extra: Option<Bound<'_, PyAny>>) -> PyResult<()> {
        let py = asset.py();
        let key = self.key.bind(py);
        if !is_asset(key, "AssetAliasUniqueKey")? {
            return Ok(());
        }
        let (asset_key, asset_extra) = if is_asset(&asset, "AssetRef")? {
            resolve(&asset)?
        } else {
            (asset_key(&asset)?, asset.getattr("extra")?)
        };
        let extra = match extra {
            Some(extra) if extra.is_truthy()? => extra,
            _ => PyDict::new(py).into_any(),
        };
        let kwargs = fields(
            py,
            [
                ("source_alias_name", key.getattr("name")?),
                ("dest_asset_key", asset_key),
                ("dest_asset_extra", asset_extra),
                ("extra", extra),
            ],
        )?;
        let event = asset_type(py, "AssetAliasEvent")?.call((), Some(&kwargs))?;
        self.asset_alias_events
            .bind(py)
            .call_method1("append", (event,))?;
        Ok(())
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> PyResult<bool> {
        let py = other.py();
        let Ok(other) = other.cast::<Self>() else {
            return Ok(false);
        };
        let other = other.borrow();
        Ok(
            self._partition_key_max_length == other._partition_key_max_length
                && self.key.bind(py).eq(&other.key)?
                && self.extra.bind(py).eq(&other.extra)?
                && self
                    .asset_alias_events
                    .bind(py)
                    .eq(&other.asset_alias_events)?
                && self.partition_keys.bind(py).eq(&other.partition_keys)?,
        )
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass, mapping)]
struct OutletEventAccessors {
    #[pyo3(get, set)]
    _dict: Py<PyDict>,
}

#[pymethods]
impl OutletEventAccessors {
    #[new]
    fn new(py: Python<'_>) -> Self {
        Self {
            _dict: PyDict::new(py).unbind(),
        }
    }

    fn __len__(&self, py: Python<'_>) -> usize {
        self._dict.bind(py).len()
    }
    fn __iter__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        iter_assets(self._dict.bind(py))
    }

    fn __getitem__<'py>(&self, key: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        let py = key.py();
        let key = lookup_key(&key)?;
        let entries = self._dict.bind(py);
        if let Some(entry) = entries.get_item(&key)? {
            return Ok(entry);
        }
        let entry = Bound::new(
            py,
            OutletEventAccessor::new(py, key.clone().unbind(), None, None, None, 250)?,
        )?
        .into_any();
        Ok(entries.call_method1("setdefault", (key, entry))?)
    }

    #[pyo3(signature = (*, name=None, uri=None))]
    fn for_asset<'py>(
        slf: &Bound<'py, Self>,
        name: Option<Bound<'py, PyAny>>,
        uri: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_asset(slf.as_any(), name, uri)
    }

    #[pyo3(signature = (*, name))]
    fn for_asset_alias<'py>(
        slf: &Bound<'py, Self>,
        name: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_alias(slf.as_any(), name)
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass, mapping)]
struct InletEventsAccessor {
    query: Py<PyDict>,
    cached: Option<Py<PyList>>,
}

impl InletEventsAccessor {
    fn query<'py>(
        slf: &Bound<'py, Self>,
        field: &str,
        value: impl IntoPyObject<'py>,
    ) -> PyResult<()> {
        let mut this = slf.borrow_mut();
        this.query.bind(slf.py()).set_item(field, value)?;
        this.cached = None;
        Ok(())
    }

    fn events<'py>(slf: &Bound<'py, Self>) -> PyResult<Bound<'py, PyList>> {
        let py = slf.py();
        let params = {
            let this = slf.borrow();
            if let Some(cached) = &this.cached {
                return Ok(cached.bind(py).clone());
            }
            this.query.bind(py).copy()?
        };
        let alias = params.call_method1("pop", ("alias_name",))?;
        let endpoint = if !alias.is_none() {
            params.del_item("name")?;
            params.del_item("uri")?;
            params.set_item("alias_name", alias)?;
            "GetAssetEventByAssetAlias"
        } else {
            if params.get_item("name")?.is_none_or(|name| name.is_none())
                && params.get_item("uri")?.is_none_or(|uri| uri.is_none())
            {
                return Err(PyValueError::new_err(
                    "Either asset_name or asset_uri must be provided",
                ));
            }
            "GetAssetEventByAsset"
        };
        if params
            .get_item("extra")?
            .is_some_and(|extra| extra.cast::<PyDict>().is_ok_and(|dict| dict.is_empty()))
        {
            params.set_item("extra", py.None())?;
        }
        let result = checked(request(endpoint, &params)?)?;
        let events = object(py, "builtins", "list")?
            .call1((result.call_method0("iter_asset_event_results")?,))?
            .cast_into::<PyList>()?;
        slf.borrow_mut().cached = Some(events.clone().unbind());
        Ok(events)
    }
}

#[pymethods]
impl InletEventsAccessor {
    #[new]
    #[pyo3(signature = (asset_name=None, asset_uri=None, alias_name=None))]
    fn new(
        py: Python<'_>,
        asset_name: Option<Py<PyAny>>,
        asset_uri: Option<Py<PyAny>>,
        alias_name: Option<Py<PyAny>>,
    ) -> PyResult<Self> {
        let query = PyDict::new(py);
        for (field, value) in [
            ("name", asset_name),
            ("uri", asset_uri),
            ("alias_name", alias_name),
        ] {
            query.set_item(field, value.unwrap_or_else(|| py.None()))?;
        }
        for field in [
            "after",
            "before",
            "limit",
            "partition_key",
            "partition_key_regexp_pattern",
        ] {
            query.set_item(field, py.None())?;
        }
        query.set_item("ascending", true)?;
        query.set_item("extra", PyDict::new(py))?;
        Ok(Self {
            query: query.unbind(),
            cached: None,
        })
    }

    fn after<'py>(slf: &Bound<'py, Self>, after: Bound<'py, PyAny>) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "after", after)?;
        Ok(slf.clone())
    }
    fn before<'py>(
        slf: &Bound<'py, Self>,
        before: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "before", before)?;
        Ok(slf.clone())
    }
    #[pyo3(signature = (ascending=true))]
    fn ascending<'py>(slf: &Bound<'py, Self>, ascending: bool) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "ascending", ascending)?;
        Ok(slf.clone())
    }
    fn limit<'py>(slf: &Bound<'py, Self>, limit: Bound<'py, PyAny>) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "limit", limit)?;
        Ok(slf.clone())
    }
    fn partition_key<'py>(
        slf: &Bound<'py, Self>,
        key: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "partition_key", key)?;
        Ok(slf.clone())
    }
    fn partition_key_regexp_pattern<'py>(
        slf: &Bound<'py, Self>,
        pattern: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "partition_key_regexp_pattern", pattern)?;
        Ok(slf.clone())
    }
    fn extra<'py>(
        slf: &Bound<'py, Self>,
        key: Bound<'py, PyAny>,
        value: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, Self>> {
        let mut this = slf.borrow_mut();
        this.query
            .bind(slf.py())
            .get_item("extra")?
            .expect("extra query exists")
            .set_item(key, value)?;
        this.cached = None;
        Ok(slf.clone())
    }
    fn __iter__<'py>(slf: &Bound<'py, Self>) -> PyResult<Bound<'py, PyAny>> {
        Ok(Self::events(slf)?.try_iter()?.into_any())
    }
    fn __len__(slf: &Bound<'_, Self>) -> PyResult<usize> {
        Ok(Self::events(slf)?.len())
    }
    fn __getitem__<'py>(
        slf: &Bound<'py, Self>,
        key: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        Self::events(slf)?.as_any().get_item(key)
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass, mapping)]
struct InletEventsAccessors {
    inlets: Py<PyAny>,
    assets: Py<PyDict>,
    aliases: Py<PyDict>,
}

#[pymethods]
impl InletEventsAccessors {
    #[new]
    fn new(inlets: Bound<'_, PyAny>) -> PyResult<Self> {
        let py = inlets.py();
        let assets = PyDict::new(py);
        let aliases = PyDict::new(py);
        for inlet in inlets.try_iter()? {
            let inlet = inlet?;
            if is_asset(&inlet, "Asset")? {
                assets.set_item(asset_key(&inlet)?, inlet)?;
            } else if is_asset(&inlet, "AssetAlias")? {
                aliases.set_item(alias_key(&inlet)?, inlet)?;
            } else if is_asset(&inlet, "AssetNameRef")? || is_asset(&inlet, "AssetUriRef")? {
                let asset = asset_from_ref(&inlet)?;
                assets.set_item(asset_key(&asset)?, asset)?;
            }
        }
        Ok(Self {
            inlets: inlets.unbind(),
            assets: assets.unbind(),
            aliases: aliases.unbind(),
        })
    }

    fn __iter__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(self.inlets.bind(py).try_iter()?.into_any())
    }
    fn __len__(&self, py: Python<'_>) -> PyResult<usize> {
        self.inlets.bind(py).len()
    }

    fn __getitem__<'py>(&self, key: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        let py = key.py();
        let entry = if key.is_instance_of::<PyInt>() {
            let entry = self.inlets.bind(py).get_item(&key)?;
            if !is_asset(&entry, "Asset")?
                && !is_asset(&entry, "AssetAlias")?
                && !is_asset(&entry, "AssetRef")?
            {
                return Err(PyIndexError::new_err(key.unbind()));
            }
            entry
        } else {
            key
        };
        let assets = self.assets.bind(py);
        let params = if is_asset(&entry, "Asset")? {
            let asset = assets.as_any().get_item(asset_key(&entry)?)?;
            fields(
                py,
                [
                    ("asset_name", asset.getattr("name")?),
                    ("asset_uri", asset.getattr("uri")?),
                ],
            )?
        } else if is_asset(&entry, "AssetAlias")? {
            let alias = self
                .aliases
                .bind(py)
                .as_any()
                .get_item(alias_key(&entry)?)?;
            fields(py, [("alias_name", alias.getattr("name")?)])?
        } else {
            let (field, param) = if is_asset(&entry, "AssetNameRef")? {
                ("name", "asset_name")
            } else if is_asset(&entry, "AssetUriRef")? {
                ("uri", "asset_uri")
            } else {
                return Err(PyTypeError::new_err(format!(
                    "`key` is of unknown type ({})",
                    entry.get_type().name()?
                )));
            };
            let value = entry.getattr(field)?;
            let mut found = false;
            for (key, _) in assets {
                if key.getattr(field)?.eq(&value)? {
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(PyKeyError::new_err(entry.unbind()));
            }
            fields(py, [(param, value)])?
        };
        object(py, MODULE_PATH, "InletEventsAccessor")?.call((), Some(&params))
    }

    #[pyo3(signature = (*, name=None, uri=None))]
    fn for_asset<'py>(
        slf: &Bound<'py, Self>,
        name: Option<Bound<'py, PyAny>>,
        uri: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_asset(slf.as_any(), name, uri)
    }

    #[pyo3(signature = (*, name))]
    fn for_asset_alias<'py>(
        slf: &Bound<'py, Self>,
        name: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_alias(slf.as_any(), name)
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass, mapping)]
struct TriggeringAssetEventsAccessor {
    events: Py<PyDict>,
}

#[pymethods]
impl TriggeringAssetEventsAccessor {
    #[new]
    fn new(events: Py<PyDict>) -> Self {
        Self { events }
    }

    #[classmethod]
    fn build<'py>(
        cls: &Bound<'py, PyType>,
        events: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = events.py();
        let grouped = PyDict::new(py);
        let asset_key = asset_type(py, "AssetUniqueKey")?;
        let alias_key = asset_type(py, "AssetAliasUniqueKey")?;
        for event in events.try_iter()? {
            let event = event?;
            let asset = event.getattr("asset")?;
            let key = asset_key.call(
                (),
                Some(&fields(
                    py,
                    [
                        ("name", asset.getattr("name")?),
                        ("uri", asset.getattr("uri")?),
                    ],
                )?),
            )?;
            grouped
                .call_method1("setdefault", (key, PyList::empty(py)))?
                .call_method1("append", (&event,))?;
            for alias in event.getattr("source_aliases")?.try_iter()? {
                let key =
                    alias_key.call((), Some(&fields(py, [("name", alias?.getattr("name")?)])?))?;
                grouped
                    .call_method1("setdefault", (key, PyList::empty(py)))?
                    .call_method1("append", (&event,))?;
            }
        }
        cls.call1((grouped,))
    }

    fn __len__(&self, py: Python<'_>) -> usize {
        self.events.bind(py).len()
    }
    fn __iter__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        iter_assets(self.events.bind(py))
    }
    fn __getitem__<'py>(&self, key: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        self.events
            .bind(key.py())
            .as_any()
            .get_item(lookup_key(&key)?)
    }

    #[pyo3(signature = (*, name=None, uri=None))]
    fn for_asset<'py>(
        slf: &Bound<'py, Self>,
        name: Option<Bound<'py, PyAny>>,
        uri: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_asset(slf.as_any(), name, uri)
    }

    #[pyo3(signature = (*, name))]
    fn for_asset_alias<'py>(
        slf: &Bound<'py, Self>,
        name: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_alias(slf.as_any(), name)
    }
}

fn add_abc<T: PyTypeInfo>(module: &Bound<'_, PyModule>, abc: &str) -> PyResult<()> {
    let py = module.py();
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__slots__", ())?;
    let base = py.get_type::<T>();
    let name = base.name()?;
    let class = object(py, "abc", "ABCMeta")?.call1((
        &name,
        (base, object(py, "collections.abc", abc)?),
        namespace,
    ))?;
    module.add(name, class)
}

fn register_events(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("_asset_ref_cache", PyDict::new(module.py()))?;
    module.add_class::<OutletEventAccessor>()?;
    add_abc::<OutletEventAccessors>(module, "Mapping")?;
    add_abc::<InletEventsAccessor>(module, "Sequence")?;
    add_abc::<InletEventsAccessors>(module, "Mapping")?;
    add_abc::<TriggeringAssetEventsAccessor>(module, "Mapping")
}

const CONFIG: &str = "airflow.sdk.configuration";
const REF_KEY: &str = "__airflow_state_ref__";

#[pyfunction]
fn _get_worker_state_store_backend(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let kwargs = PyDict::new(py);
    kwargs.set_item("fallback", "")?;
    let name = object(py, CONFIG, "conf")?.call_method(
        "get",
        ("workers", "state_store_backend"),
        Some(&kwargs),
    )?;
    if !name.is_truthy()? {
        return Ok(py.None().into_bound(py));
    }
    let result = crate::compat::objects::loader(py)?
        .call_method1("import_string", (&name,))
        .and_then(|class| class.call0());
    match result {
        Err(error)
            if error.is_instance_of::<PyImportError>(py)
                || error.is_instance_of::<PyAttributeError>(py) =>
        {
            let problem = PyValueError::new_err(format!(
                "Could not load worker state backend {}. Check the [workers] state_backend config value. Error: {}",
                name.repr()?,
                error.value(py).str()?
            ));
            problem.set_cause(py, Some(error));
            Err(problem)
        }
        result => result,
    }
}

fn backend(py: Python<'_>) -> PyResult<Option<Bound<'_, PyAny>>> {
    let backend = object(py, MODULE_PATH, "_get_worker_state_store_backend")?.call0()?;
    Ok((!backend.is_none()).then_some(backend))
}

enum Scope {
    Task {
        id: Py<PyAny>,
        scope: Py<PyAny>,
    },
    Asset {
        name: Option<Py<PyAny>>,
        uri: Option<Py<PyAny>>,
        by_name: bool,
    },
}

impl Scope {
    fn label(&self) -> &'static str {
        match self {
            Self::Task { .. } => "Task",
            Self::Asset { .. } => "Asset",
        }
    }

    fn stats(&self) -> &'static str {
        match self {
            Self::Task { .. } => "task_state_store",
            Self::Asset { .. } => "asset_state_store",
        }
    }

    fn reference_api(&self, operation: &str) -> String {
        format!(
            "{operation}_{}_state_store_{}",
            self.label().to_ascii_lowercase(),
            if operation == "serialize" {
                "to_ref"
            } else {
                "from_ref"
            }
        )
    }

    fn identity<'py>(&self, py: Python<'py>) -> (&'static str, Bound<'py, PyAny>) {
        match self {
            Self::Task { id, .. } => ("ti_id", id.bind(py).clone()),
            Self::Asset { name, uri, by_name } => {
                if *by_name {
                    ("name", name.as_ref().expect("named asset").bind(py).clone())
                } else {
                    ("uri", uri.as_ref().expect("asset URI").bind(py).clone())
                }
            }
        }
    }

    fn external<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match self {
            Self::Task { scope, .. } => Ok(scope.bind(py).clone()),
            Self::Asset { name, uri, .. } => {
                let params = PyDict::new(py);
                params.set_item("name", name)?;
                params.set_item("uri", uri)?;
                object(py, MODULE_PATH, "AssetScope")?.call((), Some(&params))
            }
        }
    }

    fn suffix(&self) -> &'static str {
        match self {
            Self::Task { .. } => "",
            Self::Asset { by_name: true, .. } => "ByName",
            Self::Asset { .. } => "ByUri",
        }
    }
}

enum Call {
    Supervisor(Py<PyAny>),
    Cleanup {
        backend: Py<PyAny>,
        scope: Py<PyAny>,
        key: Option<Py<PyAny>>,
    },
}

impl OperationCall for Call {
    fn invoke(&self, py: Python<'_>, asynchronous: bool) -> PyResult<Py<PyAny>> {
        let result = match self {
            Self::Supervisor(request) => {
                let method = if asynchronous { "asend" } else { "send" };
                supervisor(py)?.call_method1(method, (request,))?
            }
            Self::Cleanup {
                backend,
                scope,
                key,
            } => {
                let backend = backend.bind(py);
                match key {
                    Some(key) => backend.call_method1(
                        if asynchronous { "adelete" } else { "delete" },
                        (scope, key),
                    )?,
                    None => backend
                        .call_method1(if asynchronous { "aclear" } else { "clear" }, (scope,))?,
                }
            }
        };
        Ok(result.unbind())
    }
}

type Step = Operation<Call>;
pub(crate) fn increment(py: Python<'_>, event: &str, tags: &Bound<'_, PyAny>) -> PyResult<()> {
    // An initialized SDK metrics backend exposes stats on its package.
    let metrics = match py.import("airflow.sdk._shared.observability.metrics") {
        Ok(metrics) => metrics,
        Err(err)
            if err.is_instance_of::<pyo3::exceptions::PyModuleNotFoundError>(py)
                && err.value(py).getattr("name")?.eq("airflow.sdk._shared")? =>
        {
            return Ok(());
        }
        Err(err) => return Err(err),
    };
    if metrics.hasattr("stats")? {
        let params = fields(py, [("tags", tags.clone())])?;
        metrics
            .getattr("stats")?
            .call_method("incr", (event,), Some(&params))?;
    }
    Ok(())
}

struct Store {
    scope: Scope,
    stats_tags: Py<PyAny>,
}

impl Store {
    fn new(py: Python<'_>, scope: Scope, stats_tags: Option<Py<PyAny>>) -> PyResult<Self> {
        let stats_tags = match stats_tags {
            Some(tags) if tags.bind(py).is_truthy()? => tags,
            _ => PyDict::new(py).into_any().unbind(),
        };
        Ok(Self { scope, stats_tags })
    }

    fn incr(&self, py: Python<'_>, event: &str) -> PyResult<()> {
        increment(
            py,
            &format!("{}.{event}", self.scope.stats()),
            self.stats_tags.bind(py),
        )
    }

    fn message<'py>(
        &self,
        py: Python<'py>,
        verb: &str,
        key: Option<&Py<PyAny>>,
    ) -> PyResult<(String, Bound<'py, PyDict>)> {
        let params = fields(py, [self.scope.identity(py)])?;
        if let Some(key) = key {
            params.set_item("key", key)?;
        }
        Ok((
            format!(
                "{verb}{}StateStore{}",
                self.scope.label(),
                self.scope.suffix()
            ),
            params,
        ))
    }

    fn get(
        slf: Py<PyAny>,
        store: &Self,
        py: Python<'_>,
        key: Py<PyAny>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Step> {
        let (name, params) = store.message(py, "Get", Some(&key))?;
        Ok(later(
            Call::Supervisor(message(&name, &params)?.unbind()),
            move |py, result| {
                let response = result?.into_bound(py);
                let value = with_store(slf.bind(py), |store| store.read(&response, &key, default))?;
                Ok(Operation::Done(value))
            },
        ))
    }

    fn read(
        &self,
        response: &Bound<'_, PyAny>,
        key: &Py<PyAny>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        let py = response.py();
        if let Some(error) = response_error(response)? {
            let reason = match self.scope {
                Scope::Task { .. } => "TASK_STORE_NOT_FOUND",
                Scope::Asset { .. } => "ASSET_STORE_NOT_FOUND",
            };
            if !missing(&error, py, reason)? {
                return Err(error);
            }
        }
        let found = response.is_instance(&object(
            py,
            COMMS,
            &format!("{}StateStoreResult", self.scope.label()),
        )?)?;
        self.incr(py, if found { "read_found" } else { "read_absent" })?;
        if !found {
            return Ok(default.unwrap_or_else(|| py.None()));
        }
        let stored = response.getattr("value")?;
        if let Some(backend) = backend(py)? {
            if let Ok(marker) = stored.cast::<PyDict>()
                && let Some(reference) = marker.get_item(REF_KEY)?
                && reference.is_truthy()?
            {
                return Ok(backend
                    .call_method1(self.scope.reference_api("deserialize"), (reference,))?
                    .unbind());
            }
            let msg = "was not written through the configured state backend — returning raw stored value. To use the backend, ensure the task that wrote this key had the same backend configured.";
            match &self.scope {
                Scope::Task { .. } => logger(py)?
                    .call_method1("warning", (format!("Task store key %r {msg}"), key))?,
                Scope::Asset { .. } => logger(py)?.call_method1(
                    "warning",
                    (
                        format!("Asset store key %r for asset %r {msg}"),
                        key,
                        self.scope.identity(py).1,
                    ),
                )?,
            };
        }
        Ok(stored.unbind())
    }

    fn set(
        slf: Py<PyAny>,
        store: &Self,
        py: Python<'_>,
        key: Py<PyAny>,
        value: Py<PyAny>,
        retention: Option<Py<PyAny>>,
    ) -> PyResult<Step> {
        if value.bind(py).is_none() {
            return Err(PyValueError::new_err("Cannot set value as None"));
        }
        let (name, params) = store.message(py, "Set", Some(&key))?;
        if matches!(store.scope, Scope::Task { .. }) {
            params.set_item("expires_at", expires_at(py, retention)?)?;
        }
        let stored = if let Some(backend) = backend(py)? {
            let kwargs = fields(
                py,
                [
                    ("value", value.into_bound(py)),
                    ("key", key.bind(py).clone()),
                    ("scope", store.scope.external(py)?),
                ],
            )?;
            let reference =
                backend.call_method(store.scope.reference_api("serialize"), (), Some(&kwargs))?;
            fields(py, [(REF_KEY, reference)])?.into_any()
        } else {
            value.into_bound(py)
        };
        params.set_item("value", &stored)?;
        let request = message(&name, &params)?;
        let limit: isize = object(py, CONFIG, "conf")?
            .call_method1("getint", ("state_store", "max_value_storage_bytes"))?
            .extract()?;
        if limit > 0 {
            let size = object(py, "json", "dumps")?.call1((stored,))?.len()?;
            if size > limit as usize {
                logger(py)?.call_method1("warning", (
                    format!("{} store value for key %r is %d bytes, which exceeds configured max_value_storage_bytes=%d. Consider configuring [workers] state_store_backend to offload large payloads.", store.scope.label()),
                    key, size, limit,
                ))?;
            }
        }
        Ok(later(
            Call::Supervisor(request.unbind()),
            move |py, result| {
                result?;
                with_store(slf.bind(py), |store| store.incr(py, "write"))?;
                Ok(Operation::Done(py.None()))
            },
        ))
    }

    fn cleanup(
        slf: Py<PyAny>,
        store: &Self,
        py: Python<'_>,
        key: Option<Py<PyAny>>,
    ) -> PyResult<Step> {
        let (verb, stat) = if key.is_some() {
            ("Delete", Some("delete"))
        } else if matches!(store.scope, Scope::Task { .. }) {
            ("Clear", Some("clear"))
        } else {
            ("Clear", None)
        };
        let (name, params) = store.message(py, verb, key.as_ref())?;
        Ok(later(
            Call::Supervisor(message(&name, &params)?.unbind()),
            move |py, result| {
                result?;
                with_store(slf.bind(py), |store| {
                    if let Some(stat) = stat {
                        store.incr(py, stat)?;
                    }
                    match backend(py)? {
                        Some(backend) => Ok(later(
                            Call::Cleanup {
                                backend: backend.unbind(),
                                scope: store.scope.external(py)?.unbind(),
                                key,
                            },
                            |py, result| {
                                result?;
                                Ok(Operation::Done(py.None()))
                            },
                        )),
                        None => Ok(Operation::Done(py.None())),
                    }
                })
            },
        ))
    }
}

fn with_store<T>(
    slf: &Bound<'_, PyAny>,
    operation: impl FnOnce(&Store) -> PyResult<T>,
) -> PyResult<T> {
    if let Ok(task) = slf.cast::<TaskStateStoreAccessor>() {
        operation(&task.borrow().0)
    } else {
        operation(&slf.cast::<AssetStateStoreAccessor>()?.borrow().0)
    }
}

fn expires_at(py: Python<'_>, retention: Option<Py<PyAny>>) -> PyResult<Bound<'_, PyAny>> {
    let delta = match retention {
        Some(value) if value.bind(py).is(&object(py, MODULE_PATH, "NEVER_EXPIRE")?) => {
            return Ok(py.None().into_bound(py));
        }
        Some(value) => value.into_bound(py),
        None => {
            let days: i64 = object(py, CONFIG, "conf")?
                .call_method1("getint", ("state_store", "default_retention_days"))?
                .extract()?;
            if days < 0 {
                return Err(PyValueError::new_err(format!(
                    "[state_store] default_retention_days must be >= 0, got {days}. Set to 0 to disable expiry."
                )));
            }
            if days == 0 {
                return Ok(py.None().into_bound(py));
            }
            let params = PyDict::new(py);
            params.set_item("days", days)?;
            object(py, "datetime", "timedelta")?.call((), Some(&params))?
        }
    };
    let now = object(py, "datetime", "datetime")?
        .call_method1("now", (object(py, "datetime", "UTC")?,))?;
    now.call_method1("__add__", (delta,))
}

fn read_step(slf: &Bound<'_, PyAny>, key: Py<PyAny>, default: Option<Py<PyAny>>) -> PyResult<Step> {
    with_store(slf, |store| {
        Store::get(slf.clone().unbind(), store, slf.py(), key, default)
    })
}

fn write_step(
    slf: &Bound<'_, PyAny>,
    key: Py<PyAny>,
    value: Py<PyAny>,
    retention: Option<Py<PyAny>>,
) -> PyResult<Step> {
    with_store(slf, |store| {
        Store::set(slf.clone().unbind(), store, slf.py(), key, value, retention)
    })
}

fn cleanup_step(slf: &Bound<'_, PyAny>, key: Option<Py<PyAny>>) -> PyResult<Step> {
    with_store(slf, |store| {
        Store::cleanup(slf.clone().unbind(), store, slf.py(), key)
    })
}

#[pyfunction(signature = (slf, key, default=None))]
fn aget<'py>(
    slf: &Bound<'py, PyAny>,
    key: Py<PyAny>,
    default: Option<Py<PyAny>>,
) -> PyResult<AsyncStep<'py>> {
    let slf = single_if_group(slf)?;
    run_async(slf.py(), read_step(&slf, key, default)?)
}

#[pyfunction(signature = (slf, key, value, *, retention=None))]
fn aset<'py>(
    slf: &Bound<'py, PyAny>,
    key: Py<PyAny>,
    value: Py<PyAny>,
    retention: Option<Py<PyAny>>,
) -> PyResult<AsyncStep<'py>> {
    run_async(slf.py(), write_step(slf, key, value, retention)?)
}

#[pyfunction(name = "aset")]
fn aset_asset<'py>(
    slf: &Bound<'py, PyAny>,
    key: Py<PyAny>,
    value: Py<PyAny>,
) -> PyResult<AsyncStep<'py>> {
    let slf = single_if_group(slf)?;
    run_async(slf.py(), write_step(&slf, key, value, None)?)
}

#[pyfunction]
fn adelete<'py>(slf: &Bound<'py, PyAny>, key: Py<PyAny>) -> PyResult<AsyncStep<'py>> {
    let slf = single_if_group(slf)?;
    run_async(slf.py(), cleanup_step(&slf, Some(key))?)
}

#[pyfunction]
fn aclear<'py>(slf: &Bound<'py, PyAny>) -> PyResult<AsyncStep<'py>> {
    let slf = single_if_group(slf)?;
    run_async(slf.py(), cleanup_step(&slf, None)?)
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass)]
struct TaskStateStoreAccessor(Store);

#[pymethods]
impl TaskStateStoreAccessor {
    #[new]
    #[pyo3(signature = (ti_id, scope, stats_tags=None))]
    fn new(
        py: Python<'_>,
        ti_id: Py<PyAny>,
        scope: Py<PyAny>,
        stats_tags: Option<Py<PyAny>>,
    ) -> PyResult<Self> {
        Ok(Self(Store::new(
            py,
            Scope::Task { id: ti_id, scope },
            stats_tags,
        )?))
    }

    #[pyo3(signature = (key, default=None))]
    fn get(
        slf: &Bound<'_, Self>,
        key: Py<PyAny>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        run_sync(slf.py(), read_step(slf.as_any(), key, default)?)
    }

    #[pyo3(signature = (key, value, *, retention=None))]
    fn set(
        slf: &Bound<'_, Self>,
        key: Py<PyAny>,
        value: Py<PyAny>,
        retention: Option<Py<PyAny>>,
    ) -> PyResult<()> {
        run_sync(slf.py(), write_step(slf.as_any(), key, value, retention)?)?;
        Ok(())
    }

    fn delete(slf: &Bound<'_, Self>, key: Py<PyAny>) -> PyResult<()> {
        run_sync(slf.py(), cleanup_step(slf.as_any(), Some(key))?)?;
        Ok(())
    }

    fn clear(slf: &Bound<'_, Self>) -> PyResult<()> {
        run_sync(slf.py(), cleanup_step(slf.as_any(), None)?)?;
        Ok(())
    }

    fn _clear_backend_only(&self, py: Python<'_>) -> PyResult<()> {
        if let Some(backend) = backend(py)? {
            backend.call_method1("clear", (self.0.scope.external(py)?,))?;
        }
        Ok(())
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> PyResult<bool> {
        let Ok(other) = other.cast::<Self>() else {
            return Ok(false);
        };
        let py = other.py();
        self.0
            .scope
            .identity(py)
            .1
            .eq(other.borrow().0.scope.identity(py).1)
    }

    fn __hash__(&self, py: Python<'_>) -> PyResult<isize> {
        self.0.scope.identity(py).1.hash()
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        Ok(format!(
            "<TaskStateStoreAccessor ti_id={}>",
            self.0.scope.identity(py).1.str()?
        ))
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass)]
struct AssetStateStoreAccessor(Store);

#[pymethods]
impl AssetStateStoreAccessor {
    #[new]
    #[pyo3(signature = (*, name=None, uri=None, stats_tags=None))]
    fn new(
        py: Python<'_>,
        name: Option<Py<PyAny>>,
        uri: Option<Py<PyAny>>,
        stats_tags: Option<Py<PyAny>>,
    ) -> PyResult<Self> {
        let truthy = |value: &Option<Py<PyAny>>| {
            value
                .as_ref()
                .map_or(Ok(false), |value| value.bind(py).is_truthy())
        };
        let by_name = truthy(&name)?;
        if !by_name && !truthy(&uri)? {
            return Err(PyValueError::new_err(
                "Either `name` or `uri` must be provided",
            ));
        }
        Ok(Self(Store::new(
            py,
            Scope::Asset { name, uri, by_name },
            stats_tags,
        )?))
    }

    #[pyo3(signature = (key, default=None))]
    fn get(
        slf: &Bound<'_, Self>,
        key: Py<PyAny>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        run_sync(slf.py(), read_step(slf.as_any(), key, default)?)
    }

    fn set(slf: &Bound<'_, Self>, key: Py<PyAny>, value: Py<PyAny>) -> PyResult<()> {
        run_sync(slf.py(), write_step(slf.as_any(), key, value, None)?)?;
        Ok(())
    }

    fn delete(slf: &Bound<'_, Self>, key: Py<PyAny>) -> PyResult<()> {
        run_sync(slf.py(), cleanup_step(slf.as_any(), Some(key))?)?;
        Ok(())
    }

    fn clear(slf: &Bound<'_, Self>) -> PyResult<()> {
        run_sync(slf.py(), cleanup_step(slf.as_any(), None)?)?;
        Ok(())
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> PyResult<bool> {
        let Ok(other) = other.cast::<Self>() else {
            return Ok(false);
        };
        let py = other.py();
        self.identity(py)?.eq(other.borrow().identity(py)?)
    }

    fn __hash__(&self, py: Python<'_>) -> PyResult<isize> {
        self.identity(py)?.hash()
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        let (field, value) = self.0.scope.identity(py);
        Ok(format!(
            "<AssetStateStoreAccessor {field}={}>",
            value.repr()?
        ))
    }
}

impl AssetStateStoreAccessor {
    fn identity<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, pyo3::types::PyTuple>> {
        let Scope::Asset { name, uri, .. } = &self.0.scope else {
            unreachable!()
        };
        pyo3::types::PyTuple::new(
            py,
            [
                name.as_ref()
                    .map_or_else(|| py.None(), |name| name.clone_ref(py)),
                uri.as_ref()
                    .map_or_else(|| py.None(), |uri| uri.clone_ref(py)),
            ],
        )
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass, mapping)]
struct AssetStateStoreAccessors {
    by_name: Py<PyDict>,
    by_uri: Py<PyDict>,
}

fn asset_selector<'py>(
    asset: &Bound<'py, PyAny>,
) -> PyResult<Option<(&'static str, Bound<'py, PyAny>)>> {
    let field = if is_asset(asset, "Asset")? || is_asset(asset, "AssetNameRef")? {
        "name"
    } else if is_asset(asset, "AssetUriRef")? {
        "uri"
    } else {
        return Ok(None);
    };
    Ok(Some((field, asset.getattr(field)?)))
}

impl AssetStateStoreAccessors {
    fn single<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let count = self.by_name.bind(py).len() + self.by_uri.bind(py).len();
        if count != 1 {
            return Err(PyValueError::new_err(format!(
                "Task has {count} concrete inlets and outlets — use context['asset_state_store'][MY_ASSET] to specify which"
            )));
        }
        let dict = if self.by_name.bind(py).is_empty() {
            self.by_uri.bind(py)
        } else {
            self.by_name.bind(py)
        };
        Ok(dict.iter().next().expect("one asset accessor").1)
    }
}

fn single_if_group<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    if let Ok(group) = slf.cast::<AssetStateStoreAccessors>() {
        group.borrow().single(slf.py())
    } else {
        Ok(slf.clone())
    }
}

#[pymethods]
impl AssetStateStoreAccessors {
    #[new]
    #[pyo3(signature = (inlets, outlets=None, stats_tags=None))]
    fn new(
        inlets: Bound<'_, PyAny>,
        outlets: Option<Bound<'_, PyAny>>,
        stats_tags: Option<Py<PyAny>>,
    ) -> PyResult<Self> {
        let py = inlets.py();
        let by_name = PyDict::new(py);
        let by_uri = PyDict::new(py);
        let class = object(py, MODULE_PATH, "AssetStateStoreAccessor")?;
        let register = |field: &str, value: Bound<'_, PyAny>, overwrite: bool| -> PyResult<()> {
            let target = if field == "name" { &by_name } else { &by_uri };
            if overwrite || !target.contains(&value)? {
                let params = fields(py, [(field, value.clone())])?;
                params.set_item("stats_tags", &stats_tags)?;
                target.set_item(value, class.call((), Some(&params))?)?;
            }
            Ok(())
        };
        for inlet in inlets.try_iter()? {
            let inlet = inlet?;
            if let Some((field, value)) = asset_selector(&inlet)? {
                register(field, value, true)?;
            } else if is_asset(&inlet, "AssetAlias")? {
                let response = request(
                    "GetAssetsByAlias",
                    &fields(py, [("alias_name", inlet.getattr("name")?)])?,
                )?;
                if response.is_instance(&object(py, COMMS, "AssetsByAliasResult")?)? {
                    for asset in response.getattr("assets")?.try_iter()? {
                        register("name", asset?.getattr("name")?, true)?;
                    }
                }
            }
        }
        if let Some(outlets) = outlets {
            for outlet in outlets.try_iter()? {
                if let Some((field, value)) = asset_selector(&outlet?)? {
                    register(field, value, false)?;
                }
            }
        }
        Ok(Self {
            by_name: by_name.unbind(),
            by_uri: by_uri.unbind(),
        })
    }

    fn __getitem__<'py>(&self, key: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        let py = key.py();
        let Some((field, value)) = asset_selector(&key)? else {
            return Err(PyTypeError::new_err(format!(
                "Expected Asset, AssetNameRef, or AssetUriRef; got {}",
                key.get_type().name()?
            )));
        };
        let target = if field == "name" {
            self.by_name.bind(py)
        } else {
            self.by_uri.bind(py)
        };
        target.get_item(value)?.ok_or_else(|| {
            PyKeyError::new_err(format!(
                "{} is not in this task's inlets or outlets",
                key.repr()
                    .map_or_else(|_| "<asset>".to_string(), |value| value.to_string())
            ))
        })
    }

    #[pyo3(signature = (key, default=None))]
    fn get(
        &self,
        py: Python<'_>,
        key: Py<PyAny>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        run_sync(py, read_step(&self.single(py)?, key, default)?)
    }

    fn set(&self, py: Python<'_>, key: Py<PyAny>, value: Py<PyAny>) -> PyResult<()> {
        run_sync(py, write_step(&self.single(py)?, key, value, None)?)?;
        Ok(())
    }

    fn delete(&self, py: Python<'_>, key: Py<PyAny>) -> PyResult<()> {
        run_sync(py, cleanup_step(&self.single(py)?, Some(key))?)?;
        Ok(())
    }

    fn clear(&self, py: Python<'_>) -> PyResult<()> {
        run_sync(py, cleanup_step(&self.single(py)?, None)?)?;
        Ok(())
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        let mut parts = Vec::new();
        for (field, dict) in [("name", &self.by_name), ("uri", &self.by_uri)] {
            for (key, _) in dict.bind(py) {
                parts.push(format!("{field}={}", key.repr()?));
            }
        }
        Ok(format!("<AssetStateStoreAccessors [{}]>", parts.join(", ")))
    }
}

fn add_store<T: PyTypeInfo>(
    module: &Bound<'_, PyModule>,
    name: &'static str,
    task: bool,
) -> PyResult<()> {
    let py = module.py();
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__slots__", ())?;
    let methods = AsyncMethods::new(py, MODULE_PATH, name)?;
    let set = if task {
        wrap_pyfunction!(aset, module)?
    } else {
        wrap_pyfunction!(aset_asset, module)?
    };
    for function in [
        wrap_pyfunction!(aget, module)?,
        set,
        wrap_pyfunction!(adelete, module)?,
        wrap_pyfunction!(aclear, module)?,
    ] {
        namespace.set_item(function.getattr("__name__")?, methods.wrap(function)?)?;
    }
    let class = py
        .get_type::<PyType>()
        .call1((name, (py.get_type::<T>(),), namespace))?;
    module.add(name, class)
}

#[pyfunction]
fn validate_asset_scope(scope: &Bound<'_, PyAny>) -> PyResult<()> {
    for field in ["asset_id", "name", "uri"] {
        if !scope.getattr(field)?.is_none() {
            return Ok(());
        }
    }
    Err(PyValueError::new_err(
        "An asset scope needs an ID, name or URI",
    ))
}

fn register_asset_scope(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let ns = PyDict::new(py);
    ns.set_item(
        "__post_init__",
        py.import("functools")?.call_method1(
            "partialmethod",
            (wrap_pyfunction!(validate_asset_scope, module)?,),
        )?,
    )?;
    let options = PyDict::new(py);
    options.set_item("namespace", ns)?;
    options.set_item("module", MODULE_PATH)?;
    options.set_item("frozen", true)?;
    let fields = [
        ("asset_id", "int | None", py.None()),
        ("name", "str | None", py.None()),
        ("uri", "str | None", py.None()),
    ];
    let scope = py.import("dataclasses")?.call_method(
        "make_dataclass",
        ("AssetScope", fields),
        Some(&options),
    )?;
    module.add("AssetScope", scope)
}

fn register_store(module: &Bound<'_, PyModule>) -> PyResult<()> {
    register_asset_scope(module)?;
    add_cached(
        module,
        wrap_pyfunction!(_get_worker_state_store_backend, module)?,
    )?;
    add_store::<TaskStateStoreAccessor>(module, "TaskStateStoreAccessor", true)?;
    add_store::<AssetStateStoreAccessor>(module, "AssetStateStoreAccessor", false)?;
    add_store::<AssetStateStoreAccessors>(module, "AssetStateStoreAccessors", false)
}
