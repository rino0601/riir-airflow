#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt;
use std::sync::OnceLock;

use pyo3::exceptions::{PyAttributeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyBytes, PyDict, PySet, PyTuple, PyType};

use super::events::{register_adopted_tasks, register_queued_task};
use super::{
    MODULE_PATH, WORKLOADS, attr, config, define_class, namespace, super_base, workload_type,
};

#[pyfunction]
#[pyo3(signature = (conf_source=None))]
pub(super) fn get_execution_api_server_url(
    py: Python<'_>,
    conf_source: Option<&Bound<'_, PyAny>>,
) -> PyResult<String> {
    let configured;
    let source = match conf_source {
        Some(source) => source,
        None => {
            configured = config(py)?;
            &configured
        }
    };
    let kwargs = PyDict::new(py);
    kwargs.set_item("fallback", py.None())?;
    let explicit =
        source.call_method("get", ("core", "execution_api_server_url"), Some(&kwargs))?;
    if !explicit.is_none() {
        return explicit.extract();
    }
    kwargs.set_item("fallback", "/")?;
    let base = source.call_method("get", ("api", "base_url"), Some(&kwargs))?;
    let base = base.extract::<Option<String>>()?.unwrap_or_default();
    let base = if base.is_empty() || base.starts_with('/') {
        let port = source.call_method1("getint", ("api", "port"))?;
        format!("http://localhost:{port}{base}")
    } else {
        base
    };
    Ok(format!("{}/execution/", base.trim_end_matches('/')))
}

#[pyfunction]
pub(super) fn jwt_generator<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let cfg = config(py)?;
    let tokens = py.import("airflow.api_fastapi.auth.tokens")?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("make_secret_key_if_needed", false)?;
    let signing = tokens.call_method("get_signing_args", (), Some(&kwargs))?;
    kwargs.clear();
    kwargs.update(signing.cast::<PyDict>()?.as_mapping())?;
    kwargs.set_item(
        "valid_for",
        cfg.call_method1("getint", ("execution_api", "jwt_expiration_time"))?,
    )?;
    kwargs.set_item(
        "audience",
        cfg.call_method1(
            "get_mandatory_list_value",
            ("execution_api", "jwt_audience"),
        )?
        .get_item(0)?,
    )?;
    let fallback = PyDict::new(py);
    fallback.set_item("fallback", py.None())?;
    kwargs.set_item(
        "issuer",
        cfg.call_method("get", ("api_auth", "jwt_issuer"), Some(&fallback))?,
    )?;
    tokens.getattr("JWTGenerator")?.call((), Some(&kwargs))
}

#[pyfunction]
#[pyo3(signature = (cls, **kwargs))]
pub(super) fn __init_subclass__(
    cls: &Bound<'_, PyAny>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    super_base(cls)?.call_method("__init_subclass__", (), kwargs)?;
    let py = cls.py();
    let own = cls.getattr("__dict__")?;
    let function_wrapper = attr(py, "wrapt", "FunctionWrapper")?;
    // Providers can submit work and report results without calling the base
    // implementation. Capture identity before invoking those overrides.
    for (name, adapter) in [
        (
            "queue_workload",
            wrap_pyfunction!(register_queued_task, py)?,
        ),
        (
            "try_adopt_task_instances",
            wrap_pyfunction!(register_adopted_tasks, py)?,
        ),
    ] {
        let implementation = own.call_method1("get", (name,))?;
        if implementation.is_truthy()? {
            cls.setattr(name, function_wrapper.call1((implementation, adapter))?)?;
        }
    }

    cls.setattr("_legacy_warned", PySet::empty(py)?)?;
    let supported = cls.getattr("supported_workload_types")?;
    let mut updated = supported.clone();
    for (flag, kind) in [
        ("supports_callbacks", "EXECUTE_CALLBACK"),
        ("supports_connection_test", "TEST_CONNECTION"),
    ] {
        let value = own.call_method1("get", (flag,))?;
        if value.is_instance_of::<PyBool>() {
            let enabled = value.is_truthy()?;
            let (verb, preposition) = if enabled {
                ("Add", "to")
            } else {
                ("Remove", "from")
            };
            warn(
                py,
                &format!(
                    "{}: setting `{flag} = {value}` as a class attribute is deprecated. {verb} `WorkloadType.{kind}` {preposition} `supported_workload_types` instead.",
                    cls.getattr("__name__")?,
                ),
            )?;
            updated = update_workload_types(&updated, workload_type(py, kind)?, enabled)?;
            cls.delattr(flag)?;
        }
    }
    if !updated.is(&supported) && !own.contains("supported_workload_types")? {
        cls.setattr("supported_workload_types", updated)?;
    }
    for (legacy, replacement) in [
        ("trigger_tasks", "trigger_workloads"),
        ("trigger_connection_tests", "trigger_workloads"),
        (
            "order_queued_tasks_by_priority",
            "_get_workloads_to_schedule",
        ),
    ] {
        if own.contains(legacy)? {
            warn(
                py,
                &format!(
                    "{} overrides `{legacy}`, which BaseExecutor no longer calls: the override will not be invoked during scheduling. Override `{replacement}` instead.",
                    cls.getattr("__name__")?,
                ),
            )?;
        }
    }
    Ok(())
}

fn module_log(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("logging")?
        .call_method1("getLogger", (MODULE_PATH,))
}

fn warn(py: Python<'_>, message: &str) -> PyResult<()> {
    py.import("warnings")?.call_method1(
        "warn",
        (
            message,
            attr(py, "airflow.exceptions", "RemovedInAirflow4Warning")?,
            2,
        ),
    )?;
    module_log(py)?.call_method1("warning", (message,))?;
    Ok(())
}

#[pyfunction]
pub(super) fn _warn_legacy_property(
    cls: &Bound<'_, PyAny>,
    prop_name: &str,
    message: &str,
) -> PyResult<()> {
    let warned = cls.getattr("_legacy_warned")?;
    if !warned.contains(prop_name)? {
        warned.call_method1("add", (prop_name,))?;
        warn(cls.py(), message)?;
    }
    Ok(())
}

fn update_workload_types<'py>(
    supported: &Bound<'py, PyAny>,
    kind: Bound<'py, PyAny>,
    enabled: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let operation = if enabled { "union" } else { "difference" };
    supported.call_method1(operation, (PyTuple::new(supported.py(), [kind])?,))
}

#[pyfunction]
pub(super) fn _set_workload_type_supported(
    slf: &Bound<'_, PyAny>,
    workload_type: Bound<'_, PyAny>,
    supported: bool,
) -> PyResult<()> {
    let updated = update_workload_types(
        &slf.getattr("supported_workload_types")?,
        workload_type,
        supported,
    )?;
    slf.setattr("supported_workload_types", updated)
}

#[pyclass(module = "airflow.executors.base_executor", frozen)]
pub(super) struct LegacyWorkloadFlag {
    name: &'static str,
    kind: &'static str,
}

impl LegacyWorkloadFlag {
    pub(super) fn new(name: &'static str, kind: &'static str) -> Self {
        Self { name, kind }
    }
}

#[pymethods]
impl LegacyWorkloadFlag {
    fn __get__(
        &self,
        instance: Option<&Bound<'_, PyAny>>,
        owner: Option<&Bound<'_, PyType>>,
    ) -> PyResult<bool> {
        let target = instance
            .or_else(|| owner.map(Bound::as_any))
            .ok_or_else(|| {
                PyTypeError::new_err(format!(
                    "{} must be accessed through a BaseExecutor class or instance",
                    self.name
                ))
            })?;
        self.warn(target)?;
        target
            .getattr("supported_workload_types")?
            .contains(workload_type(target.py(), self.kind)?)
    }

    fn __set__(&self, instance: &Bound<'_, PyAny>, value: bool) -> PyResult<()> {
        self.warn(instance)?;
        instance.call_method1(
            "_set_workload_type_supported",
            (workload_type(instance.py(), self.kind)?, value),
        )?;
        Ok(())
    }
}

impl LegacyWorkloadFlag {
    fn warn(&self, target: &Bound<'_, PyAny>) -> PyResult<()> {
        target.call_method1(
            "_warn_legacy_property",
            (
                self.name,
                format!(
                    "{} is deprecated. Use WorkloadType.{} in supported_workload_types instead.",
                    self.name, self.kind,
                ),
            ),
        )?;
        Ok(())
    }
}

#[pyfunction]
#[pyo3(signature = (slf, team_name=None))]
fn conf_init(slf: &Bound<'_, PyAny>, team_name: Option<&Bound<'_, PyAny>>) -> PyResult<()> {
    slf.setattr("team_name", team_name)
}

#[pyfunction]
#[pyo3(signature = (slf, method, *args, **kwargs))]
fn team_config<'py>(
    slf: &Bound<'py, PyAny>,
    method: &str,
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let options = match kwargs {
        Some(kwargs) => kwargs.copy()?,
        None => PyDict::new(py),
    };
    if options.contains("team_name")? {
        return Err(PyTypeError::new_err(format!(
            "{method}() got multiple values for keyword argument 'team_name'"
        )));
    }
    options.set_item("team_name", slf.getattr("team_name")?)?;
    config(py)?.call_method(method, args, Some(&options))
}

#[pyfunction]
fn utc_now(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("pendulum")?.call_method1("now", ("UTC",))
}

#[pyfunction]
fn elapsed(slf: &Bound<'_, PyAny>) -> PyResult<f64> {
    utc_now(slf.py())?
        .sub(slf.getattr("first_attempt_time")?)?
        .call_method0("total_seconds")?
        .extract()
}

#[pyfunction]
fn can_try_again(slf: &Bound<'_, PyAny>) -> PyResult<bool> {
    let tries_after_min: u64 = slf.getattr("tries_after_min")?.extract()?;
    if tries_after_min > 0 {
        return Ok(false);
    }
    let tries = slf.getattr("total_tries")?.extract::<u64>()? + 1;
    slf.setattr("total_tries", tries)?;
    let elapsed: f64 = slf.getattr("elapsed")?.extract()?;
    if elapsed > slf.getattr("MIN_SECONDS")?.extract::<f64>()? {
        slf.setattr("tries_after_min", tries_after_min + 1)?;
    }
    module_log(slf.py())?.call_method1("debug", ("elapsed=%s tries=%s", elapsed, tries))?;
    Ok(true)
}

pub(super) fn register_supporting_classes(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let method = attr(py, "functools", "partialmethod")?;
    let ns = namespace(py)?;
    ns.set_item(
        "__init__",
        method.call1((wrap_pyfunction!(conf_init, py)?,))?,
    )?;
    let forward = wrap_pyfunction!(team_config, py)?;
    for name in [
        "get",
        "getboolean",
        "getjson",
        "getint",
        "getsection",
        "has_option",
        "get_mandatory_value",
    ] {
        ns.set_item(name, method.call1((&forward, name))?)?;
    }
    define_class(module, "ExecutorConf", PyTuple::empty(py), ns)?;

    let ns = namespace(py)?;
    ns.set_item("MIN_SECONDS", 10)?;
    ns.set_item(
        "__init__",
        method.call1((wrap_pyfunction!(retry_init, py)?,))?,
    )?;
    ns.set_item(
        "can_try_again",
        method.call1((wrap_pyfunction!(can_try_again, py)?,))?,
    )?;
    ns.set_item(
        "elapsed",
        attr(py, "builtins", "property")?.call1((wrap_pyfunction!(elapsed, py)?,))?,
    )?;
    define_class(module, "RunningRetryAttemptType", PyTuple::empty(py), ns)
}

#[pyfunction]
fn retry_init(slf: &Bound<'_, PyAny>) -> PyResult<()> {
    slf.setattr("total_tries", 0)?;
    slf.setattr("tries_after_min", 0)?;
    slf.setattr("first_attempt_time", utc_now(slf.py())?)
}

#[pyfunction]
#[pyo3(signature = (workload, *, server=None, dry_run=false, subprocess_logs_to_stdout=None, proctitle=None))]
pub(super) fn run_workload<'py>(
    workload: &Bound<'py, PyAny>,
    server: Option<&Bound<'py, PyAny>>,
    dry_run: bool,
    subprocess_logs_to_stdout: Option<bool>,
    proctitle: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = workload.py();
    let kwargs = PyDict::new(py);
    let log_to_stdout = match subprocess_logs_to_stdout {
        Some(value) => value,
        None => {
            kwargs.set_item("fallback", false)?;
            let configured = config(py)?.call_method(
                "getboolean",
                ("logging", "task_logs_to_stdout"),
                Some(&kwargs),
            )?;
            kwargs.clear();
            configured.extract()?
        }
    };
    if py.import("sys")?.getattr("platform")?.ne("darwin")? {
        let title = match proctitle {
            Some(title) if title.is_truthy()? => title.extract()?,
            _ => format!("airflow supervisor: {}", workload.getattr("display_name")?),
        };
        #[cfg(target_os = "linux")]
        relocate_environment(py)?;
        let _ = crate::process_title::set_title(&title);
    }
    if let Some(server) = server {
        kwargs.set_item("server", server)?;
    } else {
        kwargs.set_item("server", get_execution_api_server_url(py, None)?)?;
    }
    let (module, supervisor) = if workload.is_instance(&attr(py, WORKLOADS, "ExecuteTask")?)? {
        copy_fields(
            &kwargs,
            workload,
            &["ti", "bundle_info", "dag_rel_path", "token", "log_path"],
        )?;
        kwargs.set_item("dry_run", dry_run)?;
        kwargs.set_item("subprocess_logs_to_stdout", log_to_stdout)?;
        match workload.getattr("sentry_integration") {
            Ok(value) => kwargs.set_item("sentry_integration", value)?,
            Err(error) if error.is_instance_of::<PyAttributeError>(py) => {
                kwargs.set_item("sentry_integration", "")?
            }
            Err(error) => return Err(error),
        }
        ("airflow.sdk.execution_time.supervisor", "supervise_task")
    } else if workload.is_instance(&attr(py, WORKLOADS, "ExecuteCallback")?)? {
        copy_fields(
            &kwargs,
            workload,
            &["dag_rel_path", "log_path", "bundle_info", "token"],
        )?;
        let callback = workload.getattr("callback")?;
        let data = callback.getattr("data")?;
        let encoding_key = attr(
            py,
            "airflow.executors.workloads.callback",
            "CALLBACK_KWARGS_ENCODING_KEY",
        )?;
        let encoding = data.call_method1("get", (encoding_key,))?;
        if encoding.is_truthy()? {
            kwargs.set_item("callback_kwargs_encoding", encoding)?;
        }
        kwargs.set_item("id", callback.getattr("id")?)?;
        kwargs.set_item("callback_path", data.call_method1("get", ("path", ""))?)?;
        kwargs.set_item(
            "callback_kwargs",
            data.call_method1("get", ("kwargs", PyDict::new(py)))?,
        )?;
        (
            "airflow.sdk.execution_time.callback_supervisor",
            "supervise_callback",
        )
    } else if workload.is_instance(&attr(py, WORKLOADS, "TestConnection")?)? {
        copy_fields(
            &kwargs,
            workload,
            &[
                "connection_test_id",
                "connection_id",
                "timeout",
                "token",
                "team_name",
            ],
        )?;
        (
            "airflow.sdk.execution_time.connection_test_supervisor",
            "supervise_connection_test",
        )
    } else {
        return Err(PyValueError::new_err(format!(
            "Unknown workload type: {}",
            workload.get_type().name()?
        )));
    };
    attr(py, module, supervisor)?.call((), Some(&kwargs))
}

fn copy_fields(
    kwargs: &Bound<'_, PyDict>,
    object: &Bound<'_, PyAny>,
    names: &[&str],
) -> PyResult<()> {
    for name in names {
        kwargs.set_item(name, object.getattr(*name)?)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn relocate_environment(py: Python<'_>) -> PyResult<()> {
    static RELOCATED: OnceLock<()> = OnceLock::new();
    if RELOCATED.get().is_some() {
        return Ok(());
    }
    let os = py.import("os")?;
    let fsdecode = os.getattr("fsdecode")?;
    let live = PyDict::new(py);
    for (key, value) in std::env::vars_os() {
        let key = fsdecode.call1((PyBytes::new(py, key.as_bytes()),))?;
        let value = fsdecode.call1((PyBytes::new(py, value.as_bytes()),))?;
        live.set_item(key, value)?;
    }
    os.getattr("environ")?.call_method1("update", (live,))?;
    RELOCATED.set(()).ok();
    Ok(())
}
