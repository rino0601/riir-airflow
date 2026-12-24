use pyo3::exceptions::PyNotImplementedError;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyModule, PyType};

use crate::compat::python::async_support::{AsyncMethods, AsyncStep, continue_with};
use crate::compat::python::sdk::definitions::connection;

pub const MODULE_PATH: &str = "airflow.sdk.bases.hook";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    MODULE
        .get_or_try_init(py, || {
            let module = PyModule::new(py, MODULE_PATH)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            Ok(module.unbind())
        })
        .map(|module| module.bind(py).clone())
}

#[pyfunction(signature = (slf, logger_name=None))]
fn __init__(slf: &Bound<'_, PyAny>, logger_name: Option<&Bound<'_, PyAny>>) -> PyResult<()> {
    let py = slf.py();
    let base = py.import(MODULE_PATH)?.getattr("BaseHook")?;
    py.import("builtins")?
        .call_method1("super", (base, slf))?
        .call_method0("__init__")?;
    slf.setattr("_log_config_logger_name", "airflow.task.hooks")?;
    slf.setattr("_logger_name", logger_name)
}

fn connection_class(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import(connection::MODULE_PATH)?.getattr("Connection")
}

fn log_connection(connection: Bound<'_, PyAny>) -> PyResult<Bound<'_, PyAny>> {
    connection
        .py()
        .import(MODULE_PATH)?
        .getattr("log")?
        .call_method1(
            "debug",
            (
                "Connection Retrieved '%s' (via task-sdk)",
                connection.getattr("conn_id")?,
            ),
        )?;
    Ok(connection)
}

/// Resolve a connection by ID through the task SDK.
#[pyfunction]
fn get_connection<'py>(
    cls: &Bound<'py, PyAny>,
    conn_id: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    log_connection(connection_class(cls.py())?.call_method1("get", (conn_id,))?)
}

/// Resolve a connection by ID in the calling async task.
#[pyfunction]
fn aget_connection<'py>(
    cls: &Bound<'py, PyAny>,
    conn_id: &Bound<'py, PyAny>,
) -> PyResult<AsyncStep<'py>> {
    let pending = connection_class(cls.py())?.call_method1("async_get", (conn_id,))?;
    continue_with(pending, |result| {
        Ok((log_connection(result.get_item(0)?)?, None))
    })
}

fn provider_hook<'py>(
    connection: &Bound<'py, PyAny>,
    hook_params: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = PyDict::new(connection.py());
    kwargs.set_item("hook_params", hook_params)?;
    connection.call_method("get_hook", (), Some(&kwargs))
}

/// Return the default provider hook for this connection ID.
#[pyfunction(signature = (cls, conn_id, hook_params=None))]
fn get_hook<'py>(
    cls: &Bound<'py, PyAny>,
    conn_id: &Bound<'py, PyAny>,
    hook_params: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let connection = cls.call_method1("get_connection", (conn_id,))?;
    provider_hook(&connection, hook_params)
}

/// Return the default provider hook after awaiting connection lookup.
#[pyfunction(signature = (cls, conn_id, hook_params=None))]
fn aget_hook<'py>(
    cls: &Bound<'py, PyAny>,
    conn_id: &Bound<'py, PyAny>,
    hook_params: Option<Py<PyAny>>,
) -> PyResult<AsyncStep<'py>> {
    let pending = cls.call_method1("aget_connection", (conn_id,))?;
    continue_with(pending, move |result| {
        let hook = provider_hook(
            &result.get_item(0)?,
            hook_params.as_ref().map(|params| params.bind(result.py())),
        )?;
        Ok((hook, None))
    })
}

/// Return the underlying connection for this hook.
#[pyfunction]
fn get_conn(slf: &Bound<'_, PyAny>) -> PyResult<()> {
    let _ = slf;
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction]
fn get_connection_form_widgets<'py>(cls: &Bound<'py, PyAny>) -> Bound<'py, PyDict> {
    PyDict::new(cls.py())
}

#[pyfunction]
fn get_ui_field_behaviour<'py>(cls: &Bound<'py, PyAny>) -> Bound<'py, PyDict> {
    PyDict::new(cls.py())
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let logging_mixin = py
        .import("airflow.sdk.definitions._internal.logging_mixin")?
        .getattr("LoggingMixin")?;
    module.add(
        "log",
        py.import("logging")?
            .call_method1("getLogger", (MODULE_PATH,))?,
    )?;

    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item(
        "__doc__",
        "Base class for hooks that interact with external systems.",
    )?;
    let partialmethod = py.import("functools")?.getattr("partialmethod")?;
    for method in [
        wrap_pyfunction!(__init__, module)?,
        wrap_pyfunction!(get_conn, module)?,
    ] {
        namespace.set_item(method.getattr("__name__")?, partialmethod.call1((method,))?)?;
    }
    let classmethod = py.import("builtins")?.getattr("classmethod")?;
    for method in [
        wrap_pyfunction!(get_connection, module)?,
        wrap_pyfunction!(get_hook, module)?,
        wrap_pyfunction!(get_connection_form_widgets, module)?,
        wrap_pyfunction!(get_ui_field_behaviour, module)?,
    ] {
        namespace.set_item(method.getattr("__name__")?, classmethod.call1((method,))?)?;
    }
    let asynchronous = AsyncMethods::new(py, MODULE_PATH, "BaseHook")?;
    for method in [
        wrap_pyfunction!(aget_connection, module)?,
        wrap_pyfunction!(aget_hook, module)?,
    ] {
        namespace.set_item(
            method.getattr("__name__")?,
            classmethod.call1((asynchronous.wrap(method)?,))?,
        )?;
    }
    let class = py
        .get_type::<PyType>()
        .call1(("BaseHook", (logging_mixin,), namespace))?;
    module.add("BaseHook", class)
}
