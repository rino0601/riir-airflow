use pyo3::exceptions::{PyDeprecationWarning, PyKeyError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{IntoPyDict, PyCFunction, PyDict};

use crate::compat::python::async_support::{
    AsyncMethods, AsyncStep, continue_with, continue_with_result,
};

use super::{MODULE_PATH, conf, method, object, warn};

const TOKENS: &str = "airflow.api_fastapi.auth.tokens";
static DEFAULT_EXPIRATION: PyOnceLock<Py<PyAny>> = PyOnceLock::new();

fn expiration() -> Py<PyAny> {
    Python::attach(|py| {
        DEFAULT_EXPIRATION
            .get(py)
            .expect("JWT expiration initialized before constructing BaseAuthManager")
            .clone_ref(py)
    })
}

#[pyfunction(signature = (manager, /, token))]
fn revoke_token(manager: &Bound<'_, PyAny>, token: &Bound<'_, PyAny>) -> PyResult<()> {
    manager
        .call_method0("_get_token_validator")?
        .call_method1("revoke_token", (token,))?;
    Ok(())
}

fn deserialize<'py>(
    manager: &Bound<'py, PyAny>,
    claims: &Bound<'py, PyAny>,
) -> PyResult<AsyncStep<'py>> {
    let py = manager.py();
    match manager.call_method1("deserialize_user", (claims,)) {
        Ok(user) => Ok((user, None)),
        Err(error)
            if error.is_instance_of::<PyValueError>(py)
                || error.is_instance_of::<PyKeyError>(py) =>
        {
            log_token_error(
                py,
                "Couldn't deserialize user from token, JWT token is not valid: %s",
                &error,
            )?;
            let message = error.value(py).str()?;
            Err(invalid_token(py, message)?)
        }
        Err(error) => Err(error),
    }
}

fn invalid_token<'py>(py: Python<'py>, message: impl IntoPyObject<'py>) -> PyResult<PyErr> {
    Ok(PyErr::from_value(
        object(py, "jwt", "InvalidTokenError")?.call1((message,))?,
    ))
}

fn log_token_error(py: Python<'_>, message: &str, error: &PyErr) -> PyResult<()> {
    py.import("logging")?
        .call_method1("getLogger", (MODULE_PATH,))?
        .call_method1("error", (message, error.value(py)))?;
    Ok(())
}

fn log_invalid_claims<'py>(
    py: Python<'py>,
    result: PyResult<Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    if let Err(error) = &result {
        if error
            .value(py)
            .is_instance(&object(py, "jwt", "InvalidTokenError")?)?
        {
            log_token_error(py, "JWT token is not valid: %s", error)?;
        }
    }
    result
}

#[pyfunction(signature = (manager, /, token))]
fn get_user_from_token<'py>(
    manager: &Bound<'py, PyAny>,
    token: &Bound<'py, PyAny>,
) -> PyResult<AsyncStep<'py>> {
    let pending = log_invalid_claims(
        manager.py(),
        manager
            .call_method0("_get_token_validator")
            .and_then(|validator| validator.call_method1("avalidated_claims", (token,))),
    )?;
    let manager = manager.clone().unbind();
    continue_with_result(pending, move |result, py| {
        let claims = log_invalid_claims(py, result.and_then(|result| result.get_item(0)))?;
        let jti = claims.call_method1("get", ("jti",))?;
        if !jti.is_truthy()? {
            return deserialize(manager.bind(py), &claims);
        }

        // Revocation storage and expiry cleanup belong to Airflow's token store.
        // Run its synchronous check off the event loop, as upstream does.
        let revoked =
            object(py, "airflow.models.revoked_token", "RevokedToken")?.getattr("is_revoked")?;
        let pending =
            object(py, "starlette.concurrency", "run_in_threadpool")?.call1((revoked, jti))?;
        let manager = manager.clone_ref(py);
        let claims = claims.unbind();
        continue_with(pending, move |result| {
            let py = result.py();
            if result.get_item(0)?.is_truthy()? {
                return Err(invalid_token(py, "Token has been revoked")?);
            }
            deserialize(manager.bind(py), claims.bind(py))
        })
    })
}

#[pyfunction(signature = (manager, /, user, *, expiration_time_in_seconds=expiration()),
    text_signature = "(self, /, user, *, expiration_time_in_seconds=...)")]
fn generate_jwt<'py>(
    py: Python<'py>,
    manager: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    expiration_time_in_seconds: Py<PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = [("expiration_time_in_seconds", expiration_time_in_seconds)].into_py_dict(py)?;
    let signer = manager.call_method("_get_token_signer", (), Some(&kwargs))?;
    signer.call_method1(
        "generate",
        (manager.call_method1("serialize_user", (user,))?,),
    )
}

#[pyfunction(signature = (manager, /, user, *, expiration_time_in_seconds=expiration()),
    text_signature = "(self, /, user, *, expiration_time_in_seconds=...)")]
fn generate_api_jwt<'py>(
    py: Python<'py>,
    manager: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    expiration_time_in_seconds: Py<PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = [("expiration_time_in_seconds", expiration_time_in_seconds)].into_py_dict(py)?;
    manager.call_method("generate_jwt", (user,), Some(&kwargs))
}

#[pyfunction]
fn _get_jwt_audience(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let conf = conf(py)?;
    if conf
        .call_method1("has_option", ("api_auth", "jwt_audience"))?
        .is_truthy()?
    {
        return conf.call_method1("get", ("api_auth", "jwt_audience"));
    }
    if conf
        .call_method1("has_option", ("api", "jwt_audience"))?
        .is_truthy()?
    {
        warn(
            "The `[api] jwt_audience` configuration option is deprecated and was never documented. It was read only by the JWT signer due to a bug; the validator always read `[api_auth] jwt_audience`. Move the value to `[api_auth] jwt_audience` (env var `AIRFLOW__API_AUTH__JWT_AUDIENCE`). Support for the `[api]` location will be removed in a future release.".to_owned(),
            py.get_type::<PyDeprecationWarning>().as_any(),
            1,
        )?;
        return conf.call_method1("get", ("api", "jwt_audience"));
    }
    Ok(pyo3::types::PyString::new(py, "apache-airflow").into_any())
}

#[pyfunction(signature = (class, /, expiration_time_in_seconds=expiration()),
    text_signature = "(cls, /, expiration_time_in_seconds=...)")]
fn _get_token_signer<'py>(
    py: Python<'py>,
    class: &Bound<'py, PyAny>,
    expiration_time_in_seconds: Py<PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let tokens = py.import(TOKENS)?;
    let options = tokens
        .call_method0("get_signing_args")?
        .cast_into::<PyDict>()?;
    options.set_item("valid_for", expiration_time_in_seconds)?;
    options.set_item("audience", class.call_method0("_get_jwt_audience")?)?;
    tokens.getattr("JWTGenerator")?.call((), Some(&options))
}

#[pyfunction(signature = (class, /))]
fn _get_token_validator<'py>(class: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = class.py();
    let tokens = py.import(TOKENS)?;
    let options = tokens
        .call_method0("get_sig_validation_args")?
        .cast_into::<PyDict>()?;
    options.set_item(
        "leeway",
        conf(py)?.call_method1("getint", ("api_auth", "jwt_leeway"))?,
    )?;
    options.set_item("audience", class.call_method0("_get_jwt_audience")?)?;
    tokens.getattr("JWTValidator")?.call((), Some(&options))
}

pub(super) fn register(
    module: &Bound<'_, PyModule>,
    namespace: &Bound<'_, PyDict>,
    asynchronous: &AsyncMethods<'_>,
) -> PyResult<()> {
    let py = module.py();
    DEFAULT_EXPIRATION.get_or_try_init(py, || {
        Ok::<_, PyErr>(
            conf(py)?
                .call_method1("getint", ("api_auth", "jwt_expiration_time"))?
                .unbind(),
        )
    })?;
    for function in [
        wrap_pyfunction!(revoke_token, module)?,
        wrap_pyfunction!(generate_jwt, module)?,
        wrap_pyfunction!(generate_api_jwt, module)?,
    ] {
        namespace.set_item(function.getattr("__name__")?, method(function)?)?;
    }

    let cache = object(py, "functools", "cache")?;
    let classmethod = object(py, "builtins", "classmethod")?;
    for function in [
        wrap_pyfunction!(_get_token_signer, module)?,
        wrap_pyfunction!(_get_token_validator, module)?,
    ] {
        namespace.set_item(
            function.getattr("__name__")?,
            classmethod.call1((cache.call1((function,))?,))?,
        )?;
    }

    let audience = wrap_pyfunction!(_get_jwt_audience, module)?;
    namespace.set_item(
        "_get_jwt_audience",
        object(py, "builtins", "staticmethod")?.call1((audience,))?,
    )?;
    let start: Bound<'_, PyCFunction> = wrap_pyfunction!(get_user_from_token, module)?;
    namespace.set_item("get_user_from_token", asynchronous.wrap(start)?)?;
    Ok(())
}
