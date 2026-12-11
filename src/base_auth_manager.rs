mod resources;
mod tokens;

use pyo3::exceptions::{PyKeyError, PyNotImplementedError, PyUserWarning};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{IntoPyDict, PyCFunction, PyDict, PyList, PyModule, PyString, PyTuple};

use crate::python_await::AsyncMethods;

pub const MODULE_PATH: &str = "airflow.api_fastapi.auth.managers.base_auth_manager";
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

fn object<'py>(py: Python<'py>, module: &str, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import(module)?.getattr(name)
}

fn conf(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    object(py, "airflow.configuration", "conf")
}

fn warn(message: String, category: &Bound<'_, PyAny>, stacklevel: usize) -> PyResult<()> {
    category
        .py()
        .import("warnings")?
        .call_method1("warn", (message, category, stacklevel))?;
    Ok(())
}

// MethodType preserves Python override and super() binding while __wrapped__
// exposes each native function's signature to decorators and inspect.
#[pyclass(dict, module = "airflow.api_fastapi.auth.managers.base_auth_manager")]
struct AuthMethod {
    function: Py<PyCFunction>,
}

#[pymethods]
impl AuthMethod {
    fn __get__<'py>(
        slf: &Bound<'py, Self>,
        instance: Option<&Bound<'py, PyAny>>,
        _owner: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        match instance {
            Some(instance) => object(slf.py(), "types", "MethodType")?.call1((slf, instance)),
            None => Ok(slf.as_any().clone()),
        }
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn __call__<'py>(
        &self,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.function.bind(args.py()).call(args, kwargs)
    }
}

fn method(function: Bound<'_, PyCFunction>) -> PyResult<Bound<'_, AuthMethod>> {
    let descriptor = Bound::new(
        function.py(),
        AuthMethod {
            function: function.clone().unbind(),
        },
    )?;
    for name in ["__name__", "__doc__", "__module__"] {
        descriptor.setattr(name, function.getattr(name)?)?;
    }
    let name: String = function.getattr("__name__")?.extract()?;
    descriptor.setattr("__qualname__", format!("BaseAuthManager.{name}"))?;
    descriptor.setattr("__wrapped__", function)?;
    Ok(descriptor)
}

#[pyfunction(signature = (manager, /))]
fn init(manager: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = manager.py();
    if !conf(py)?
        .call_method1("getboolean", ("core", "multi_team"))?
        .is_truthy()?
    {
        return Ok(());
    }
    let configured = manager.call_method0("_get_teams")?;
    let stored = resources::with_session(py, resources::team_names)?;
    for (source, target, names, other) in [
        ("auth manager", "database", &configured, stored.as_any()),
        ("database", "auth manager", stored.as_any(), &configured),
    ] {
        let missing = names.call_method1("difference", (other,))?;
        if missing.is_truthy()? {
            warn(
                format!(
                    "Teams defined in the {source} are not present in the {target} ({}).",
                    missing.repr()?
                ),
                py.get_type::<PyUserWarning>().as_any(),
                1,
            )?;
        }
    }
    Ok(())
}

#[pyfunction(signature = (manager, /))]
fn _is_authorized_view_team_aware(manager: &Bound<'_, PyAny>) -> PyResult<bool> {
    let py = manager.py();
    let inspect = py.import("inspect")?;
    let parameters = inspect
        .call_method1("signature", (manager.getattr("is_authorized_view")?,))?
        .getattr("parameters")?;
    if parameters.contains("team_name")? {
        return Ok(true);
    }
    let var_keyword = inspect.getattr("Parameter")?.getattr("VAR_KEYWORD")?;
    for parameter in parameters.call_method0("values")?.try_iter()? {
        if parameter?.getattr("kind")?.is(&var_keyword) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[pyfunction(signature = (manager, /, *, access_view, user, team_name=None))]
fn authorize_view<'py>(
    manager: &Bound<'py, PyAny>,
    access_view: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    team_name: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = manager.py();
    let result = (|| {
        let kwargs = [("access_view", access_view), ("user", user)].into_py_dict(py)?;
        if manager
            .getattr("_is_authorized_view_team_aware")?
            .is_truthy()?
        {
            kwargs.set_item("team_name", team_name)?;
        } else {
            let name = manager.get_type().getattr("__name__")?;
            warn(
                format!(
                    "The '{name}' auth manager is not team-aware, so team-scoped views are authorized across all teams and may be visible to users of other teams. Add the 'team_name' argument to its is_authorized_view (or upgrade the provider). Airflow 4 will require team-aware auth managers."
                ),
                &object(py, "airflow.exceptions", "RemovedInAirflow4Warning")?,
                1,
            )?;
        }
        manager.call_method("is_authorized_view", (), Some(&kwargs))
    })();
    match result {
        Err(error) if error.is_instance_of::<PyKeyError>(py) => {
            manager.call_method1("_authorize_view_unmapped_denied", (access_view,))
        }
        result => result,
    }
}

#[pyfunction(signature = (manager, /, access_view))]
fn _authorize_view_unmapped_denied(
    manager: &Bound<'_, PyAny>,
    access_view: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    let name = manager.get_type().getattr("__name__")?;
    let view = access_view.getattr("name")?;
    warn(
        format!(
            "The '{name}' auth manager cannot map the '{view}' view, so access to it is denied. This usually means the auth manager provider is older than Airflow core; upgrade it to a version that supports this view."
        ),
        manager.py().get_type::<PyUserWarning>().as_any(),
        1,
    )?;
    Ok(false)
}

#[pyfunction(signature = (manager, /, *, assigned_users, user))]
fn is_authorized_hitl_task(
    manager: &Bound<'_, PyAny>,
    assigned_users: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    let _ = manager;
    assigned_users.contains(user.call_method0("get_id")?)
}

#[pyfunction(signature = (manager, /, *, method, user, details=None))]
fn is_authorized_team(
    manager: &Bound<'_, PyAny>,
    method: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
    details: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let _ = (manager, method, user, details);
    Err(PyNotImplementedError::new_err(
        "The auth manager you are using is not compatible with multi-team. In order to run Airflow in multi-team mode you need to use an auth manager compatible with it.",
    ))
}

#[pyfunction(signature = (manager, /))]
fn _get_teams(manager: &Bound<'_, PyAny>) -> PyResult<()> {
    let _ = manager;
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction(signature = (manager, /, *, user))]
fn get_authorized_menu_items<'py>(
    manager: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = manager.py();
    let menu = object(py, "airflow.api_fastapi.common.types", "MenuItem")?;
    let items = py.get_type::<PyList>().call1((menu,))?;
    let kwargs = [("user", user)].into_py_dict(py)?;
    manager.call_method("filter_authorized_menu_items", (items,), Some(&kwargs))
}

#[pyfunction(signature = (manager, /))]
fn get_fastapi_middlewares<'py>(manager: &Bound<'py, PyAny>) -> Bound<'py, PyList> {
    PyList::empty(manager.py())
}

#[pyfunction(signature = (manager, /))]
fn get_url_logout(manager: &Bound<'_, PyAny>) {
    let _ = manager;
}

#[pyfunction(signature = (manager, /, *, user))]
fn refresh_user(manager: &Bound<'_, PyAny>, user: &Bound<'_, PyAny>) {
    let _ = (manager, user);
}

#[pyfunction(signature = (manager, /))]
fn get_fastapi_app(manager: &Bound<'_, PyAny>) {
    let _ = manager;
}

#[pyfunction(signature = (manager, /, *, user))]
fn get_extra_menu_items<'py>(
    manager: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
) -> Bound<'py, PyList> {
    let _ = user;
    PyList::empty(manager.py())
}

#[pyfunction]
fn get_cli_commands(py: Python<'_>) -> Bound<'_, PyList> {
    PyList::empty(py)
}

#[pyfunction]
fn get_db_manager() {}

fn add_enum(module: &Bound<'_, PyModule>, name: &str, values: &[&str]) -> PyResult<()> {
    let py = module.py();
    let members = values
        .iter()
        .map(|value| (*value, *value))
        .into_py_dict(py)?;
    let options = PyDict::new(py);
    options.set_item("type", py.get_type::<PyString>())?;
    options.set_item("module", MODULE_PATH)?;
    let class = object(py, "enum", "Enum")?.call((name, members), Some(&options))?;
    class.setattr("__str__", py.get_type::<PyString>().getattr("__str__")?)?;
    module.add(name, class)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    add_enum(module, "ResourceMethod", &["GET", "POST", "PUT", "DELETE"])?;
    add_enum(
        module,
        "ExtendedResourceMethod",
        &["GET", "POST", "PUT", "DELETE", "MENU"],
    )?;
    module.add("COOKIE_NAME_JWT_TOKEN", "_token")?;

    let typing = py.import("typing")?;
    let base_user = object(
        py,
        "airflow.api_fastapi.auth.managers.models.base_user",
        "BaseUser",
    )?;
    let type_var = typing
        .getattr("TypeVar")?
        .call(("T",), Some(&[("bound", base_user)].into_py_dict(py)?))?;
    type_var.setattr("__module__", MODULE_PATH)?;
    module.add("T", &type_var)?;
    let generic = typing.getattr("Generic")?;
    let logging = object(py, "airflow.utils.log.logging_mixin", "LoggingMixin")?;
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__orig_bases__", (generic.get_item(type_var)?, &logging))?;

    for function in [
        wrap_pyfunction!(init, module)?,
        wrap_pyfunction!(authorize_view, module)?,
        wrap_pyfunction!(_authorize_view_unmapped_denied, module)?,
        wrap_pyfunction!(is_authorized_hitl_task, module)?,
        wrap_pyfunction!(is_authorized_team, module)?,
        wrap_pyfunction!(_get_teams, module)?,
        wrap_pyfunction!(get_authorized_menu_items, module)?,
        wrap_pyfunction!(get_fastapi_middlewares, module)?,
        wrap_pyfunction!(get_url_logout, module)?,
        wrap_pyfunction!(refresh_user, module)?,
        wrap_pyfunction!(get_fastapi_app, module)?,
        wrap_pyfunction!(get_extra_menu_items, module)?,
    ] {
        namespace.set_item(function.getattr("__name__")?, method(function)?)?;
    }

    let abc = py.import("abc")?;
    for function in abstract_methods(module)? {
        namespace.set_item(
            function.getattr("__name__")?,
            abc.call_method1("abstractmethod", (method(function)?,))?,
        )?;
    }
    let functools = py.import("functools")?;
    namespace.set_item(
        "_is_authorized_view_team_aware",
        functools.call_method1(
            "cached_property",
            (wrap_pyfunction!(_is_authorized_view_team_aware, module)?,),
        )?,
    )?;
    let staticmethod = object(py, "builtins", "staticmethod")?;
    for function in [
        wrap_pyfunction!(get_cli_commands, module)?,
        wrap_pyfunction!(get_db_manager, module)?,
    ] {
        namespace.set_item(
            function.getattr("__name__")?,
            staticmethod.call1((&function,))?,
        )?;
    }
    resources::register(module, &namespace)?;
    tokens::register(
        module,
        &namespace,
        &AsyncMethods::new(py, MODULE_PATH, "BaseAuthManager")?,
    )?;

    let class = abc.call_method1(
        "ABCMeta",
        ("BaseAuthManager", (generic, logging), namespace),
    )?;
    module.add("BaseAuthManager", class)
}

#[pyfunction(signature = (manager, /, token))]
fn deserialize_user(manager: &Bound<'_, PyAny>, token: &Bound<'_, PyAny>) {
    let _ = (manager, token);
}

#[pyfunction(signature = (manager, /, user))]
fn serialize_user(manager: &Bound<'_, PyAny>, user: &Bound<'_, PyAny>) {
    let _ = (manager, user);
}

#[pyfunction(signature = (manager, /, **kwargs))]
fn get_url_login(manager: &Bound<'_, PyAny>, kwargs: Option<&Bound<'_, PyDict>>) {
    let _ = (manager, kwargs);
}

#[pyfunction(signature = (manager, /, *, method, user, details=None))]
fn is_authorized_configuration(
    manager: &Bound<'_, PyAny>,
    method: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
    details: Option<&Bound<'_, PyAny>>,
) {
    let _ = (manager, method, user, details);
}

#[pyfunction(signature = (manager, /, *, method, user, details=None))]
fn is_authorized_connection(
    manager: &Bound<'_, PyAny>,
    method: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
    details: Option<&Bound<'_, PyAny>>,
) {
    let _ = (manager, method, user, details);
}

#[pyfunction(signature = (manager, /, *, method, user, access_entity=None, details=None))]
fn is_authorized_dag(
    manager: &Bound<'_, PyAny>,
    method: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
    access_entity: Option<&Bound<'_, PyAny>>,
    details: Option<&Bound<'_, PyAny>>,
) {
    let _ = (manager, method, user, access_entity, details);
}

#[pyfunction(signature = (manager, /, *, method, user, details=None))]
fn is_authorized_asset(
    manager: &Bound<'_, PyAny>,
    method: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
    details: Option<&Bound<'_, PyAny>>,
) {
    let _ = (manager, method, user, details);
}

#[pyfunction(signature = (manager, /, *, method, user, details=None))]
fn is_authorized_asset_alias(
    manager: &Bound<'_, PyAny>,
    method: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
    details: Option<&Bound<'_, PyAny>>,
) {
    let _ = (manager, method, user, details);
}

#[pyfunction(signature = (manager, /, *, method, user, details=None))]
fn is_authorized_pool(
    manager: &Bound<'_, PyAny>,
    method: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
    details: Option<&Bound<'_, PyAny>>,
) {
    let _ = (manager, method, user, details);
}

#[pyfunction(signature = (manager, /, *, method, user, details=None))]
fn is_authorized_variable(
    manager: &Bound<'_, PyAny>,
    method: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
    details: Option<&Bound<'_, PyAny>>,
) {
    let _ = (manager, method, user, details);
}

#[pyfunction(signature = (manager, /, *, access_view, user, team_name=None))]
fn is_authorized_view(
    manager: &Bound<'_, PyAny>,
    access_view: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
    team_name: Option<&Bound<'_, PyAny>>,
) {
    let _ = (manager, access_view, user, team_name);
}

#[pyfunction(signature = (manager, /, *, method, resource_name, user))]
fn is_authorized_custom_view(
    manager: &Bound<'_, PyAny>,
    method: &Bound<'_, PyAny>,
    resource_name: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
) {
    let _ = (manager, method, resource_name, user);
}

#[pyfunction(signature = (manager, /, menu_items, *, user))]
fn filter_authorized_menu_items(
    manager: &Bound<'_, PyAny>,
    menu_items: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
) {
    let _ = (manager, menu_items, user);
}

fn abstract_methods<'py>(module: &Bound<'py, PyModule>) -> PyResult<[Bound<'py, PyCFunction>; 13]> {
    Ok([
        wrap_pyfunction!(deserialize_user, module)?,
        wrap_pyfunction!(serialize_user, module)?,
        wrap_pyfunction!(get_url_login, module)?,
        wrap_pyfunction!(is_authorized_configuration, module)?,
        wrap_pyfunction!(is_authorized_connection, module)?,
        wrap_pyfunction!(is_authorized_dag, module)?,
        wrap_pyfunction!(is_authorized_asset, module)?,
        wrap_pyfunction!(is_authorized_asset_alias, module)?,
        wrap_pyfunction!(is_authorized_pool, module)?,
        wrap_pyfunction!(is_authorized_variable, module)?,
        wrap_pyfunction!(is_authorized_view, module)?,
        wrap_pyfunction!(is_authorized_custom_view, module)?,
        wrap_pyfunction!(filter_authorized_menu_items, module)?,
    ])
}
