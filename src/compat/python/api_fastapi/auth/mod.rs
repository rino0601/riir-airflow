pub(crate) mod managers;

use pyo3::prelude::*;
use pyo3::types::PyDict;

pub(crate) fn install(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(execution_jwt_generator, module)?)
}

#[pyfunction(name = "_execution_jwt_generator")]
pub(crate) fn execution_jwt_generator(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let cfg = py.import("airflow.configuration")?.getattr("conf")?;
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
