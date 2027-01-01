use super::timezone::datetime;
use crate::{
    executor::error,
    scheduler::{LoadedDag, Task},
};
use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    types::{PyBytes, PyDict},
};
use rusqlite::{Connection, OptionalExtension};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

#[pyclass(frozen)]
struct Shutdown(AtomicBool);

#[pymethods]
impl Shutdown {
    fn __call__(&self, _signum: i32, _frame: &Bound<'_, PyAny>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct Inputs<'py> {
    pub database: PathBuf,
    conf: Object<'py>,
    jwt: pyo3::sync::PyOnceLock<Object<'py>>,
    cache: RefCell<HashMap<String, CacheEntry>>,
    pub user: String,
    capacity: usize,
    ttl: u64,
    revalidate: u64,
    pub run_limit: i64,
    pub create_limit: i64,
    pub create_runs: bool,
    pub health_threshold: i64,
    shutdown: Bound<'py, Shutdown>,
}

impl Inputs<'_> {
    pub fn stopping(&self) -> PyResult<bool> {
        self.python().check_signals()?;
        Ok(self.shutdown.get().0.load(Ordering::Relaxed))
    }
}

pub(crate) fn with_inputs(
    py: Python<'_>,
    run: impl FnOnce(Inputs<'_>) -> PyResult<()>,
) -> PyResult<()> {
    let signal = py.import("signal")?;
    let shutdown = Bound::new(py, Shutdown(AtomicBool::new(false)))?;
    let interrupt = signal.getattr("SIGINT")?;
    let terminate = signal.getattr("SIGTERM")?;
    let install = signal.getattr("signal")?;
    let old_int = install.call1((&interrupt, &shutdown))?;
    let result = (|| {
        let old_term = install.call1((&terminate, &shutdown))?;
        let result = (|| {
            py.import("riir_airflow._bootstrap")?
                .call_method0("activate")?;
            run(Inputs::new(py, shutdown)?)
        })();
        install.call1((terminate, old_term))?;
        result
    })();
    install.call1((interrupt, old_int))?;
    result
}

type Object<'py> = Bound<'py, PyAny>;
struct CacheEntry {
    dag: std::rc::Rc<LoadedDag>,
    hash: String,
    checked: Instant,
    used: Instant,
}

fn uuid<'py>(py: Python<'py>, id: &str) -> PyResult<Object<'py>> {
    py.import("uuid")?.call_method1("UUID", (id,))
}

fn flag(obj: &Object<'_>, name: &str) -> PyResult<bool> {
    obj.getattr(name)?.is_truthy()
}

fn optional_flag(obj: &Object<'_>, name: &str) -> PyResult<bool> {
    Ok(obj.hasattr(name)? && flag(obj, name)?)
}

impl<'py> Inputs<'py> {
    pub fn python(&self) -> Python<'py> {
        self.shutdown.py()
    }

    fn new(py: Python<'py>, shutdown: Bound<'py, Shutdown>) -> PyResult<Self> {
        let conf = py.import("airflow.configuration")?.getattr("conf")?;
        let url: String = conf
            .call_method1("get", ("database", "sql_alchemy_conn"))?
            .extract()?;
        let database = crate::sqlite::file_path(&url).ok_or_else(|| {
            PyValueError::new_err("native scheduler requires a file-backed SQLite database")
        })?;
        let boolean = |section: &str, key: &str, fallback: bool| -> PyResult<bool> {
            let kwargs = PyDict::new(py);
            kwargs.set_item("fallback", fallback)?;
            conf.call_method("getboolean", (section, key), Some(&kwargs))?
                .extract()
        };
        if boolean("core", "multi_team", false)?
            || conf
                .call_method1("getboolean", ("state_store", "clear_on_success"))?
                .is_truthy()?
        {
            return Err(PyValueError::new_err(
                "native scheduling does not support multi-team or state store cleanup",
            ));
        }
        let configured = |key: &str, entries: &str| {
            conf.call_method1("getjson", ("sdk", key, PyDict::new(py)))?
                .call_method0(entries)?
                .is_truthy()
        };
        let settings = py
            .import("sys")?
            .getattr("modules")?
            .cast_into::<PyDict>()?
            .get_item("airflow.settings")?;
        let custom_hooks = if let Some(settings) = &settings {
            flag(
                &py.import("airflow.listeners.listener")?
                    .call_method0("get_listener_manager")?,
                "has_listeners",
            )? || !optional_flag(&settings.getattr("task_instance_mutation_hook")?, "is_noop")?
        } else {
            // Without core's listener manager we cannot certify plugin hooks.
            let folder: PathBuf = conf
                .call_method1("get", ("core", "plugins_folder"))?
                .extract()?;
            let filter = PyDict::new(py);
            filter.set_item("group", "airflow.plugins")?;
            let home: PathBuf = py
                .import("airflow.configuration")?
                .getattr("AIRFLOW_HOME")?
                .extract()?;
            let local = "airflow_local_settings";
            !py.import("importlib.util")?
                .call_method1("find_spec", (local,))?
                .is_none()
                || !py
                    .import("importlib.machinery")?
                    .getattr("PathFinder")?
                    .call_method1(
                        "find_spec",
                        (
                            local,
                            vec![home.join("config").to_string_lossy().into_owned()],
                        ),
                    )?
                    .is_none()
                || (folder.try_exists()? && folder.read_dir()?.next().is_some())
                || py
                    .import("importlib.metadata")?
                    .call_method("entry_points", (), Some(&filter))?
                    .is_truthy()?
                || super::provider_runtime::core_registry(py)?
                    .is_some_and(|r| !r.plugins.is_empty())
                || super::python::policies::collection_hooks(py)?
                    .getattr("task_instance_mutation_hook")?
                    .call_method0("get_hookimpls")?
                    .is_truthy()?
        };
        if custom_hooks
            || configured("coordinators", "items")?
            || configured("queue_to_coordinator", "values")?
        {
            return Err(PyValueError::new_err(
                "native scheduling requires standard task and run hooks",
            ));
        }
        Ok(Self {
            database,
            shutdown,
            user: py.import("getpass")?.call_method0("getuser")?.extract()?,
            run_limit: conf
                .call_method1("getint", ("scheduler", "max_dagruns_per_loop_to_schedule"))?
                .extract()?,
            create_limit: conf
                .call_method1("getint", ("scheduler", "max_dagruns_to_create_per_loop"))?
                .extract()?,
            create_runs: boolean("scheduler", "use_job_schedule", true)?,
            health_threshold: conf
                .call_method1("getint", ("scheduler", "scheduler_health_check_threshold"))?
                .extract()?,
            capacity: conf
                .call_method1("getint", ("scheduler", "dag_cache_size"))?
                .extract()?,
            ttl: conf
                .call_method1("getint", ("scheduler", "dag_cache_ttl"))?
                .extract()?,
            revalidate: conf
                .call_method1("getint", ("core", "min_serialized_dag_update_interval"))?
                .extract()?,
            conf,
            jwt: pyo3::sync::PyOnceLock::new(),
            cache: Default::default(),
        })
    }

    pub fn load_dag(
        &self,
        db: &Connection,
        version: &str,
    ) -> PyResult<Option<std::rc::Rc<LoadedDag>>> {
        let mut cache = self.cache.borrow_mut();
        let now = Instant::now();
        if let Some(entry) = cache.get_mut(version) {
            let age = entry.checked.elapsed().as_secs();
            if self.ttl == 0 || age < self.ttl {
                // Airflow can replace serialized data without changing the version ID.
                let fresh = age < self.revalidate;
                if fresh
                    || db
                        .query_row(
                            "SELECT dag_hash FROM serialized_dag WHERE dag_version_id = ?1",
                            [version],
                            |row| row.get::<_, String>(0),
                        )
                        .optional()
                        .map_err(error)?
                        .as_ref()
                        == Some(&entry.hash)
                {
                    if !fresh {
                        entry.checked = now;
                    }
                    entry.used = now;
                    return Ok(Some(entry.dag.clone()));
                }
            }
            cache.remove(version);
        }
        let Some((hash, data, compressed)) = db
            .query_row(
                "SELECT dag_hash, data, data_compressed FROM serialized_dag WHERE dag_version_id = ?1",
                [version],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<Vec<u8>>>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(error)?
        else {
            return Ok(None);
        };
        let py = self.python();
        let raw: Vec<u8> = if let Some(bytes) = compressed {
            py.import("zlib")?
                .call_method1("decompress", (PyBytes::new(py, &bytes),))?
                .extract()?
        } else {
            data.ok_or_else(|| PyValueError::new_err("missing serialized DAG"))?
                .into_bytes()
        };
        let dag = std::rc::Rc::new(LoadedDag::restore(&raw)?);
        if self.ttl > 0 {
            cache.retain(|_, entry| entry.checked.elapsed().as_secs() < self.ttl);
        }
        if self.capacity > 0 && cache.len() >= self.capacity {
            if let Some(old) = cache
                .iter()
                .min_by_key(|(_, v)| v.used)
                .map(|(k, _)| k.clone())
            {
                cache.remove(&old);
            }
        }
        cache.insert(
            version.to_owned(),
            CacheEntry {
                dag: dag.clone(),
                hash,
                checked: now,
                used: now,
            },
        );
        Ok(Some(dag))
    }

    pub fn workload(
        &self,
        task: &Task,
        version: &str,
        path: &str,
        data: Option<&str>,
    ) -> PyResult<(PathBuf, String)> {
        let py = self.python();
        let sdk = py.import("airflow.executors.workloads")?;
        let json = py.import("json")?;
        let decode = |value: Option<&str>| -> PyResult<_> {
            value
                .filter(|v| !v.is_empty())
                .map(|v| json.call_method1("loads", (v,)))
                .transpose()
        };
        let args = PyDict::new(py);
        args.set_item("id", &task.id)?;
        args.set_item("task_id", &task.task_id)?;
        args.set_item("dag_id", &task.dag_id)?;
        args.set_item("run_id", &task.run_id)?;
        args.set_item("dag_version_id", uuid(py, version)?)?;
        args.set_item("try_number", task.try_number)?;
        args.set_item("pool_slots", task.pool_slots)?;
        args.set_item("priority_weight", task.priority_weight.unwrap_or_default())?;
        args.set_item("context_carrier", decode(task.context_carrier.as_deref())?)?;
        args.set_item("queue", &task.queue)?;
        let ti = sdk.getattr("TaskInstanceDTO")?.call((), Some(&args))?;
        args.clear();
        args.set_item("name", &task.bundle_name)?;
        args.set_item("version", &task.bundle_version)?;
        args.set_item("version_data", decode(data)?)?;
        let bundle = sdk.getattr("BundleInfo")?.call((), Some(&args))?;
        let template = self
            .conf
            .call_method1("get", ("logging", "log_filename_template"))?;
        let iso = |date: Option<&str>| -> PyResult<Object<'_>> {
            match date.filter(|s| !s.is_empty()) {
                Some(date) => datetime(py, Some(date))?.call_method0("isoformat"),
                None => Ok(pyo3::types::PyString::new(py, "").into_any()),
            }
        };
        let logical_date = iso(Some(
            task.logical_date.as_deref().unwrap_or(&task.run_after),
        ))?;
        args.clear();
        args.set_item("try_number", task.try_number)?;
        args.set_item("log_position", "")?;
        let log_path = if template.extract::<String>()?.contains("{{") {
            args.set_item("ti", &ti)?;
            args.set_item("ts", logical_date)?;
            py.import("jinja2")?
                .getattr("Template")?
                .call1((template,))?
                .call_method("render", (), Some(&args))?
        } else {
            args.set_item("dag_id", &task.dag_id)?;
            args.set_item("task_id", &task.task_id)?;
            args.set_item("run_id", &task.run_id)?;
            args.set_item("logical_date", logical_date)?;
            args.set_item(
                "data_interval_start",
                iso(task.data_interval_start.as_deref())?,
            )?;
            args.set_item("data_interval_end", iso(task.data_interval_end.as_deref())?)?;
            template.call_method("format", (), Some(&args))?
        };
        let server = py
            .import("airflow.executors.base_executor")?
            .call_method1("get_execution_api_server_url", (&self.conf,))?;
        let execute = sdk.getattr("ExecuteTask")?;
        let jwt = self.jwt.get_or_try_init(py, || {
            super::python::api_fastapi::auth::execution_jwt_generator(py)
        })?;
        let token = execute.call_method1("generate_token", (ti.getattr("id")?.str()?, jwt))?;
        args.clear();
        args.set_item("ti", ti)?;
        args.set_item(
            "dag_rel_path",
            py.import("pathlib")?.call_method1("Path", (path,))?,
        )?;
        args.set_item("token", token)?;
        args.set_item("log_path", log_path)?;
        args.set_item("bundle_info", bundle)?;
        let workload = execute.call((), Some(&args))?;
        args.clear();
        args.set_item("mode", "json")?;
        let payload = PyDict::new(py);
        payload.set_item(
            "workload",
            workload.call_method("model_dump", (), Some(&args))?,
        )?;
        payload.set_item("server", server)?;
        Ok((
            py.import("sys")?.getattr("executable")?.extract()?,
            json.call_method1("dumps", (payload,))?.extract()?,
        ))
    }
}
