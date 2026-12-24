use crate::compat::async_support::{AsyncMethods, AsyncStep, continue_with, continue_with_result};
use pyo3::exceptions::{
    PyDeprecationWarning, PyKeyError, PyNotImplementedError, PyUserWarning, PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{IntoPyDict, PyCFunction, PyDict, PyList, PyModule, PySet, PyString, PyTuple};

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
    if !crate::compat::python::configuration::multi_team(py)? {
        return Ok(());
    }
    let configured = manager.call_method0("_get_teams")?;
    let stored = with_session(py, team_names)?;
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
    register_resources(module, &namespace)?;
    register_tokens(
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

const DETAILS_MODULE: &str = "airflow.api_fastapi.auth.managers.models.resource_details";

fn no_session() -> Py<PyAny> {
    Python::attach(|py| py.None())
}

fn read_action() -> Py<PyAny> {
    Python::attach(|py| PyString::intern(py, "GET").into_any().unbind())
}

#[derive(Clone, Copy)]
enum Resource {
    Asset,
    Connection,
    Dag,
    Pool,
    Team,
    Variable,
}

impl Resource {
    fn authorize(self) -> &'static str {
        match self {
            Self::Asset => "is_authorized_asset",
            Self::Connection => "is_authorized_connection",
            Self::Dag => "is_authorized_dag",
            Self::Pool => "is_authorized_pool",
            Self::Team => "is_authorized_team",
            Self::Variable => "is_authorized_variable",
        }
    }

    fn filter(self) -> (&'static str, &'static str) {
        match self {
            Self::Asset => ("filter_authorized_assets", "assets"),
            Self::Connection => ("filter_authorized_connections", "conn_ids"),
            Self::Dag => ("filter_authorized_dag_ids", "dag_ids"),
            Self::Pool => ("filter_authorized_pools", "pool_names"),
            Self::Team => ("filter_authorized_teams", "teams_names"),
            Self::Variable => ("filter_authorized_variables", "variable_keys"),
        }
    }

    fn details(self) -> (&'static str, &'static str) {
        match self {
            Self::Asset => ("AssetDetails", "id"),
            Self::Connection => ("ConnectionDetails", "conn_id"),
            Self::Dag => ("DagDetails", "id"),
            Self::Pool => ("PoolDetails", "name"),
            Self::Team => ("TeamDetails", "name"),
            Self::Variable => ("VariableDetails", "key"),
        }
    }

    fn has_team(self) -> bool {
        matches!(
            self,
            Self::Connection | Self::Dag | Self::Pool | Self::Variable
        )
    }

    fn query(self, connection: &Bound<'_, PyAny>) -> PyResult<String> {
        let py = connection.py();
        let dialect: String = connection.getattr("dialect")?.getattr("name")?.extract()?;
        let quote = if matches!(dialect.as_str(), "mysql" | "mariadb") {
            "`"
        } else {
            "\""
        };
        let identifier =
            |name: &str| format!("{quote}{}{quote}", name.replace(quote, &quote.repeat(2)));
        let schema: Option<String> = conf(py)?
            .call_method1("get", ("database", "sql_alchemy_schema"))?
            .extract()?;
        let table = |name: &str| match schema.as_deref() {
            Some(schema) if !schema.trim().is_empty() => {
                format!("{}.{}", identifier(schema), identifier(name))
            }
            _ => identifier(name),
        };

        Ok(match self {
            Self::Asset => format!("SELECT id, name, uri FROM {}", table("asset")),
            Self::Connection => format!("SELECT conn_id, team_name FROM {}", table("connection")),
            Self::Dag => format!(
                "SELECT d.dag_id, t.team_name FROM {} AS d \
                 JOIN {} AS b ON d.bundle_name = b.name \
                 LEFT JOIN {} AS t ON b.name = t.dag_bundle_name",
                table("dag"),
                table("dag_bundle"),
                table("dag_bundle_team")
            ),
            Self::Pool => format!("SELECT pool, team_name FROM {}", table("slot_pool")),
            Self::Team => format!("SELECT name FROM {}", table("team")),
            Self::Variable => {
                format!(
                    "SELECT {}, team_name FROM {}",
                    identifier("key"),
                    table("variable")
                )
            }
        })
    }
}

fn with_session<'py, T>(
    py: Python<'py>,
    call: impl FnOnce(&Bound<'py, PyAny>) -> PyResult<T>,
) -> PyResult<T> {
    let context = object(py, "airflow.utils.session", "create_session")?.call0()?;
    let session = context.call_method0("__enter__")?;
    let result = call(&session);
    match &result {
        Ok(_) => context.call_method1("__exit__", (py.None(), py.None(), py.None()))?,
        Err(error) => context.call_method1(
            "__exit__",
            (error.get_type(py), error.value(py), error.traceback(py)),
        )?,
    };
    result
}

// Borrow the existing transaction so callers can filter their uncommitted
// changes. Rust supplies the SQL and reads rows directly through DB-API.
fn rows<'py>(session: &Bound<'py, PyAny>, resource: Resource) -> PyResult<Bound<'py, PyAny>> {
    if session.getattr("autoflush")?.is_truthy()? {
        session.call_method0("flush")?;
    }
    let connection = session.call_method0("connection")?;
    let sql = resource.query(&connection)?;
    let cursor = connection.getattr("connection")?.call_method0("cursor")?;
    let rows = cursor
        .call_method1("execute", (sql,))
        .and_then(|_| cursor.call_method0("fetchall"));
    cursor.call_method0("close")?;
    rows
}

fn team_names<'py>(session: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PySet>> {
    let names = PySet::empty(session.py())?;
    for row in rows(session, Resource::Team)?.try_iter()? {
        names.add(row?.get_item(0)?)?;
    }
    Ok(names)
}

fn authorized<'py>(
    manager: &Bound<'py, PyAny>,
    resource: Resource,
    action: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    details: &Bound<'py, PyAny>,
) -> PyResult<bool> {
    let kwargs =
        [("method", action), ("user", user), ("details", details)].into_py_dict(manager.py())?;
    manager
        .call_method(resource.authorize(), (), Some(&kwargs))?
        .is_truthy()
}

fn batch(
    manager: &Bound<'_, PyAny>,
    resource: Resource,
    requests: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    let py = manager.py();
    for request in requests.try_iter()? {
        let request = request?;
        let kwargs = [
            ("method", request.get_item("method")?),
            ("details", request.call_method1("get", ("details",))?),
            ("user", user.clone()),
        ]
        .into_py_dict(py)?;
        if matches!(resource, Resource::Dag) {
            kwargs.set_item(
                "access_entity",
                request.call_method1("get", ("access_entity",))?,
            )?;
        }
        if !manager
            .call_method(resource.authorize(), (), Some(&kwargs))?
            .is_truthy()?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn filter<'py>(
    manager: &Bound<'py, PyAny>,
    resource: Resource,
    candidates: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    action: &Bound<'py, PyAny>,
    team: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PySet>> {
    let py = manager.py();
    let (class, key) = resource.details();
    let class = object(py, DETAILS_MODULE, class)?;
    if matches!(resource, Resource::Dag) {
        if !candidates.is_truthy()? {
            return PySet::empty(py);
        }
        let manager = manager.clone().unbind();
        let user = user.clone().unbind();
        let action = action.clone().unbind();
        let team = team.cloned().map(Bound::unbind);
        let class = class.unbind();
        let check = PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let id = args.get_item(0)?;
            let kwargs = [(key, &id)].into_py_dict(py)?;
            kwargs.set_item("team_name", team.as_ref().map(|value| value.bind(py)))?;
            let details = class.bind(py).call((), Some(&kwargs))?;
            Ok::<_, PyErr>(
                authorized(
                    manager.bind(py),
                    resource,
                    action.bind(py),
                    user.bind(py),
                    &details,
                )?
                .then(|| id.unbind()),
            )
        })?;
        let executor = object(py, "concurrent.futures", "ThreadPoolExecutor")?.call0()?;
        let result = executor.call_method1("map", (check, candidates));
        executor.call_method0("shutdown")?;
        let result = result?;
        let allowed = PySet::empty(py)?;
        for id in result.try_iter()? {
            let id = id?;
            if !id.is_none() {
                allowed.add(id)?;
            }
        }
        return Ok(allowed);
    }

    let allowed = PySet::empty(py)?;
    for candidate in candidates.try_iter()? {
        let candidate = candidate?;
        if matches!(resource, Resource::Asset) {
            let id = candidate.getattr("id")?;
            if !id.is_none() && authorized(manager, resource, action, user, &candidate)? {
                allowed.add(id)?;
            }
        } else {
            let kwargs = [(key, &candidate)].into_py_dict(py)?;
            if resource.has_team() {
                kwargs.set_item("team_name", team)?;
            }
            let details = class.call((), Some(&kwargs))?;
            if authorized(manager, resource, action, user, &details)? {
                allowed.add(candidate)?;
            }
        }
    }
    Ok(allowed)
}

fn from_database<'py>(
    manager: &Bound<'py, PyAny>,
    resource: Resource,
    user: &Bound<'py, PyAny>,
    action: &Bound<'py, PyAny>,
    session: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = manager.py();
    let (filter, parameter) = resource.filter();
    let kwargs = [("user", user), ("method", action)].into_py_dict(py)?;
    if matches!(resource, Resource::Team) {
        kwargs.set_item(parameter, team_names(session)?)?;
        return manager.call_method(filter, (), Some(&kwargs));
    }

    let rows = rows(session, resource)?;
    let allowed = PySet::empty(py)?;
    if matches!(resource, Resource::Asset) {
        let class = object(py, DETAILS_MODULE, "AssetDetails")?;
        let assets = PyList::empty(py);
        let mut ids = Vec::new();
        for row in rows.try_iter()? {
            let row = row?;
            let id = row.get_item(0)?;
            let id_text = id.str()?;
            let details = [
                ("id", id_text.clone().into_any()),
                ("name", row.get_item(1)?),
                ("uri", row.get_item(2)?),
            ]
            .into_py_dict(py)?;
            assets.append(class.call((), Some(&details))?)?;
            ids.push((id, id_text));
        }
        kwargs.set_item(parameter, assets)?;
        let result = manager.call_method(filter, (), Some(&kwargs))?;
        for (id, id_text) in ids {
            if result.contains(id_text)? {
                allowed.add(id)?;
            }
        }
    } else {
        let by_team = PyDict::new(py);
        for row in rows.try_iter()? {
            let row = row?;
            let id = row.get_item(0)?;
            if matches!(resource, Resource::Pool) && id.is_none() {
                continue;
            }
            let team = row.get_item(1)?;
            let ids = match by_team.get_item(&team)? {
                Some(ids) => ids.cast_into::<PySet>()?,
                None => {
                    let ids = PySet::empty(py)?;
                    by_team.set_item(team, &ids)?;
                    ids
                }
            };
            ids.add(id)?;
        }
        for (team, ids) in by_team {
            kwargs.set_item("team_name", team)?;
            kwargs.set_item(parameter, ids)?;
            allowed.call_method1("update", (manager.call_method(filter, (), Some(&kwargs))?,))?;
        }
    }
    Ok(allowed.into_any())
}

#[pyfunction(signature = (manager, /, *, assets, user, method=read_action()),
    text_signature = "(self, /, *, assets, user, method='GET')")]
fn filter_authorized_assets<'py>(
    manager: &Bound<'py, PyAny>,
    assets: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
) -> PyResult<Bound<'py, PySet>> {
    filter(
        manager,
        Resource::Asset,
        assets,
        user,
        method.bind(manager.py()),
        None,
    )
}

#[pyfunction(signature = (manager, /, *, user, method=read_action(), session=no_session()),
    text_signature = "(self, /, *, user, method='GET', session=None)")]
fn get_authorized_assets<'py>(
    py: Python<'py>,
    manager: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
    session: Py<PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    from_database(
        manager,
        Resource::Asset,
        user,
        method.bind(py),
        session.bind(py),
    )
}

#[pyfunction(signature = (manager, /, requests, *, user))]
fn batch_is_authorized_connection(
    manager: &Bound<'_, PyAny>,
    requests: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    batch(manager, Resource::Connection, requests, user)
}

#[pyfunction(signature = (manager, /, *, conn_ids, user, method=read_action(), team_name=None),
    text_signature = "(self, /, *, conn_ids, user, method='GET', team_name=None)")]
fn filter_authorized_connections<'py>(
    manager: &Bound<'py, PyAny>,
    conn_ids: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
    team_name: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PySet>> {
    filter(
        manager,
        Resource::Connection,
        conn_ids,
        user,
        method.bind(manager.py()),
        team_name,
    )
}

#[pyfunction(signature = (manager, /, *, user, method=read_action(), session=no_session()),
    text_signature = "(self, /, *, user, method='GET', session=None)")]
fn get_authorized_connections<'py>(
    py: Python<'py>,
    manager: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
    session: Py<PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    from_database(
        manager,
        Resource::Connection,
        user,
        method.bind(py),
        session.bind(py),
    )
}

#[pyfunction(signature = (manager, /, requests, *, user))]
fn batch_is_authorized_dag(
    manager: &Bound<'_, PyAny>,
    requests: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    batch(manager, Resource::Dag, requests, user)
}

#[pyfunction(signature = (manager, /, *, dag_ids, user, method=read_action(), team_name=None),
    text_signature = "(self, /, *, dag_ids, user, method='GET', team_name=None)")]
fn filter_authorized_dag_ids<'py>(
    manager: &Bound<'py, PyAny>,
    dag_ids: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
    team_name: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PySet>> {
    filter(
        manager,
        Resource::Dag,
        dag_ids,
        user,
        method.bind(manager.py()),
        team_name,
    )
}

#[pyfunction(signature = (manager, /, *, user, method=read_action(), session=no_session()),
    text_signature = "(self, /, *, user, method='GET', session=None)")]
fn get_authorized_dag_ids<'py>(
    py: Python<'py>,
    manager: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
    session: Py<PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    from_database(
        manager,
        Resource::Dag,
        user,
        method.bind(py),
        session.bind(py),
    )
}

#[pyfunction(signature = (manager, /, requests, *, user))]
fn batch_is_authorized_pool(
    manager: &Bound<'_, PyAny>,
    requests: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    batch(manager, Resource::Pool, requests, user)
}

#[pyfunction(signature = (manager, /, *, pool_names, user, method=read_action(), team_name=None),
    text_signature = "(self, /, *, pool_names, user, method='GET', team_name=None)")]
fn filter_authorized_pools<'py>(
    manager: &Bound<'py, PyAny>,
    pool_names: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
    team_name: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PySet>> {
    filter(
        manager,
        Resource::Pool,
        pool_names,
        user,
        method.bind(manager.py()),
        team_name,
    )
}

#[pyfunction(signature = (manager, /, *, user, method=read_action(), session=no_session()),
    text_signature = "(self, /, *, user, method='GET', session=None)")]
fn get_authorized_pools<'py>(
    py: Python<'py>,
    manager: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
    session: Py<PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    from_database(
        manager,
        Resource::Pool,
        user,
        method.bind(py),
        session.bind(py),
    )
}

#[pyfunction(signature = (manager, /, *, teams_names, user, method=read_action()),
    text_signature = "(self, /, *, teams_names, user, method='GET')")]
fn filter_authorized_teams<'py>(
    manager: &Bound<'py, PyAny>,
    teams_names: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
) -> PyResult<Bound<'py, PySet>> {
    filter(
        manager,
        Resource::Team,
        teams_names,
        user,
        method.bind(manager.py()),
        None,
    )
}

#[pyfunction(signature = (manager, /, *, user, method=read_action(), session=no_session()),
    text_signature = "(self, /, *, user, method='GET', session=None)")]
fn get_authorized_teams<'py>(
    py: Python<'py>,
    manager: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
    session: Py<PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    from_database(
        manager,
        Resource::Team,
        user,
        method.bind(py),
        session.bind(py),
    )
}

#[pyfunction(signature = (manager, /, requests, *, user))]
fn batch_is_authorized_variable(
    manager: &Bound<'_, PyAny>,
    requests: &Bound<'_, PyAny>,
    user: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    batch(manager, Resource::Variable, requests, user)
}

#[pyfunction(signature = (manager, /, *, variable_keys, user, method=read_action(), team_name=None),
    text_signature = "(self, /, *, variable_keys, user, method='GET', team_name=None)")]
fn filter_authorized_variables<'py>(
    manager: &Bound<'py, PyAny>,
    variable_keys: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
    team_name: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PySet>> {
    filter(
        manager,
        Resource::Variable,
        variable_keys,
        user,
        method.bind(manager.py()),
        team_name,
    )
}

#[pyfunction(signature = (manager, /, *, user, method=read_action(), session=no_session()),
    text_signature = "(self, /, *, user, method='GET', session=None)")]
fn get_authorized_variables<'py>(
    py: Python<'py>,
    manager: &Bound<'py, PyAny>,
    user: &Bound<'py, PyAny>,
    method: Py<PyAny>,
    session: Py<PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    from_database(
        manager,
        Resource::Variable,
        user,
        method.bind(py),
        session.bind(py),
    )
}

fn register_resources(module: &Bound<'_, PyModule>, namespace: &Bound<'_, PyDict>) -> PyResult<()> {
    for function in [
        wrap_pyfunction!(filter_authorized_assets, module)?,
        wrap_pyfunction!(batch_is_authorized_connection, module)?,
        wrap_pyfunction!(filter_authorized_connections, module)?,
        wrap_pyfunction!(batch_is_authorized_dag, module)?,
        wrap_pyfunction!(filter_authorized_dag_ids, module)?,
        wrap_pyfunction!(batch_is_authorized_pool, module)?,
        wrap_pyfunction!(filter_authorized_pools, module)?,
        wrap_pyfunction!(filter_authorized_teams, module)?,
        wrap_pyfunction!(batch_is_authorized_variable, module)?,
        wrap_pyfunction!(filter_authorized_variables, module)?,
    ] {
        namespace.set_item(function.getattr("__name__")?, method(function)?)?;
    }
    let provide_session = object(module.py(), "airflow.utils.session", "provide_session")?;
    for function in [
        wrap_pyfunction!(get_authorized_assets, module)?,
        wrap_pyfunction!(get_authorized_connections, module)?,
        wrap_pyfunction!(get_authorized_dag_ids, module)?,
        wrap_pyfunction!(get_authorized_pools, module)?,
        wrap_pyfunction!(get_authorized_teams, module)?,
        wrap_pyfunction!(get_authorized_variables, module)?,
    ] {
        namespace.set_item(
            function.getattr("__name__")?,
            provide_session.call1((method(function)?,))?,
        )?;
    }
    Ok(())
}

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

fn register_tokens(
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
