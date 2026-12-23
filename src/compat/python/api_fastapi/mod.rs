pub(crate) mod auth;

use pyo3::prelude::*;
use pyo3::types::PyDict;

pub(crate) fn installed(py: Python<'_>) -> PyResult<bool> {
    let metadata = py.import("importlib.metadata")?;
    if let Err(error) = metadata.call_method1("distribution", ("apache-airflow",)) {
        if error.matches(py, metadata.getattr("PackageNotFoundError")?)? {
            return Ok(false);
        }
        return Err(error);
    }
    Ok(true)
}

fn initialize_database(py: Python<'_>, api: &Bound<'_, PyModule>) -> PyResult<()> {
    let home = py.import("os")?.getattr("environ")?.call_method1(
        "get",
        (
            "AIRFLOW_HOME",
            py.import("airflow.configuration")?
                .getattr("AIRFLOW_HOME")?,
        ),
    )?;
    let password = py
        .import("pathlib")?
        .getattr("Path")?
        .call1((home, "standalone_admin_password.txt"))?;
    if password.call_method0("exists")?.is_truthy()? {
        return Ok(());
    }
    py.import("airflow.utils.db")?.call_method0("initdb")?;
    // SimpleAuthManager provisions its own credentials. Only FAB needs a standalone admin.
    for base in api
        .call_method0("get_auth_manager_cls")?
        .getattr("__mro__")?
        .try_iter()?
    {
        if base?
            .getattr("__module__")?
            .extract::<String>()?
            .starts_with("airflow.providers.fab.auth_manager.")
        {
            let manager = py
                .import("airflow.providers.fab.auth_manager.cli_commands.utils")?
                .call_method0("get_application_builder")?;
            let builder = manager.call_method0("__enter__")?;
            match builder
                .getattr("sm")
                .and_then(|sm| sm.call_method0("create_admin_standalone"))
            {
                Ok(_) => {
                    manager.call_method1("__exit__", (py.None(), py.None(), py.None()))?;
                }
                Err(err) => {
                    if !manager
                        .call_method1(
                            "__exit__",
                            (err.get_type(py), err.value(py), err.traceback(py)),
                        )?
                        .is_truthy()?
                    {
                        return Err(err);
                    }
                }
            }
            break;
        }
    }
    Ok(())
}

// Starlette runs only the outer router's lifespan. Bind the inner app explicitly.
#[pyclass]
struct Lifespan(Py<PyAny>);

#[pymethods]
impl Lifespan {
    fn __call__<'py>(
        &self,
        py: Python<'py>,
        _outer: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.0
            .bind(py)
            .getattr("router")?
            .call_method1("lifespan_context", (&self.0,))
    }
}

#[pyfunction]
pub(crate) async fn create_app(mount: String) -> PyResult<Py<PyAny>> {
    Python::attach(|py| {
        // Replacement modules target this precise Airflow SDK and auth manager version.
        if py
            .import("importlib.metadata")?
            .call_method1("version", ("apache-airflow",))?
            .extract::<String>()?
            == "3.4.0"
        {
            py.import("riir_airflow._bootstrap")?
                .call_method0("activate")?;
        }
        let api = py.import("airflow.api_fastapi.app")?;
        // Signing must precede execution API configuration validation.
        py.import("airflow.api_fastapi.auth.tokens")?
            .call_method0("get_signing_args")?;
        initialize_database(py, &api)?;
        let inner = api.call_method0("cached_app")?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("lifespan", Py::new(py, Lifespan(inner.clone().unbind()))?)?;
        let app = py
            .import("starlette.applications")?
            .getattr("Starlette")?
            .call((), Some(&kwargs))?;
        app.call_method1("mount", (mount, inner))?;
        Ok(app.unbind())
    })
}
