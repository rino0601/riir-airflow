use pyo3::prelude::*;
use pyo3::types::{IntoPyDict, PyCFunction, PyDict, PyList, PySet, PyString};

use super::{conf, method, object};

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

pub(super) fn with_session<'py, T>(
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

pub(super) fn team_names<'py>(session: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PySet>> {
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

pub(super) fn register(
    module: &Bound<'_, PyModule>,
    namespace: &Bound<'_, PyDict>,
) -> PyResult<()> {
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
