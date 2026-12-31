use super::timezone::datetime;
use crate::{
    executor::error,
    scheduler::{Dates, DependencyGraph, Run, Schedule, Task},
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
    cache: RefCell<HashMap<String, CacheEntry<'py>>>,
    installed: bool,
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
#[derive(Clone)]
pub(crate) enum LoadedDag<'py> {
    Manual(DependencyGraph),
    Installed(Dag<'py>),
}

struct CacheEntry<'py> {
    dag: LoadedDag<'py>,
    hash: String,
    checked: Instant,
    used: Instant,
}

fn uuid<'py>(py: Python<'py>, id: &str) -> PyResult<Object<'py>> {
    py.import("uuid")?.call_method1("UUID", (id,))
}

fn sql_date(obj: &Object<'_>, field: &str) -> PyResult<Option<String>> {
    let date = obj.getattr(field)?;
    if date.is_none() {
        return Ok(None);
    }
    let utc = obj
        .py()
        .import("datetime")?
        .getattr("timezone")?
        .getattr("utc")?;
    date.call_method1("astimezone", (utc,))?
        .call_method1("strftime", ("%Y-%m-%d %H:%M:%S.%f",))?
        .extract()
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
            installed: settings.is_some(),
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

    pub fn load_dag(&self, db: &Connection, version: &str) -> PyResult<Option<LoadedDag<'py>>> {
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
        let dag = if let Some(graph) = DependencyGraph::from_snapshot(&raw) {
            LoadedDag::Manual(graph)
        } else if self.installed {
            let json = py.import("json")?;
            let mut value = json.call_method1("loads", (PyBytes::new(py, &raw),))?;
            if value.is_instance_of::<pyo3::types::PyString>() {
                value = json.call_method1("loads", (value,))?;
            }
            // Use Airflow's in-memory deserializer with operator links disabled.
            // The serialized row and its hash already came from the scheduler transaction.
            let args = PyDict::new(py);
            args.set_item("data", value)?;
            let lazy = py
                .import("airflow.serialization.serialized_objects")?
                .getattr("LazyDeserializedDAG")?
                .call((), Some(&args))?;
            args.clear();
            args.set_item("_dag_hash", &hash)?;
            let model = py
                .import("airflow.models.serialized_dag")?
                .getattr("SerializedDagModel")?
                .call((lazy,), Some(&args))?;
            model.setattr("load_op_links", false)?;
            model.setattr("dag_version_id", uuid(py, version)?)?;
            LoadedDag::Installed(Dag::new(model.getattr("dag")?)?)
        } else {
            return Err(PyValueError::new_err(
                "unsupported serialized DAG for native scheduling",
            ));
        };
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

    pub fn logical_date(&self, date: Option<&str>) -> PyResult<LogicalDate<'py>> {
        let py = self.python();
        let value = datetime(py, date)?;
        let future = !value.is_none() && value.gt(super::timezone::utc_now(py)?)?;
        Ok(LogicalDate { value, future })
    }
}

pub(crate) struct LogicalDate<'py> {
    value: Object<'py>,
    pub future: bool,
}

impl LogicalDate<'_> {
    pub fn in_range(&self, task: &Operator<'_>) -> PyResult<bool> {
        task.in_range(&self.value)
    }
}

#[derive(Clone)]
pub(crate) struct Dag<'py> {
    value: Object<'py>,
    pub dynamic: bool,
    pub deadline: bool,
}

pub(crate) struct Operator<'py> {
    value: Object<'py>,
    pub expands: bool,
}

pub(crate) struct ScheduleInfo<'py> {
    model: Object<'py>,
    timetable: Object<'py>,
    info: Object<'py>,
    pub partition_key: bool,
    pub partition_date: bool,
}

pub(crate) struct Reference<'py> {
    model: Object<'py>,
    run: Object<'py>,
}

impl<'py> Dag<'py> {
    fn new(value: Object<'py>) -> PyResult<Self> {
        Ok(Self {
            dynamic: flag(&value, "has_dynamic_nodes")?,
            deadline: flag(&value, "deadline")?,
            value,
        })
    }

    pub fn has_outlets(&self, id: &str) -> PyResult<Option<bool>> {
        if !self.value.getattr("task_dict")?.contains(id)? {
            return Ok(None);
        }
        flag(&self.value.call_method1("get_task", (id,))?, "outlets").map(Some)
    }

    pub fn tasks(&self) -> PyResult<Vec<Operator<'py>>> {
        self.value
            .getattr("task_dict")?
            .call_method0("values")?
            .try_iter()?
            .map(|item| {
                let value = item?;
                Ok(Operator {
                    expands: value.call_method0("get_needs_expansion")?.is_truthy()?,
                    value,
                })
            })
            .collect()
    }

    pub fn next_info(&self, candidate: &Schedule) -> PyResult<Option<ScheduleInfo<'py>>> {
        let py = self.value.py();
        let args = PyDict::new(py);
        args.set_item("dag_id", &candidate.dag_id)?;
        let d = &candidate.dates;
        for (name, date) in [
            ("next_dagrun", &d.next_dagrun),
            (
                "next_dagrun_data_interval_start",
                &d.next_dagrun_data_interval_start,
            ),
            (
                "next_dagrun_data_interval_end",
                &d.next_dagrun_data_interval_end,
            ),
            ("next_dagrun_create_after", &d.next_dagrun_create_after),
        ] {
            args.set_item(name, datetime(py, date.as_deref())?)?;
        }
        let model = py
            .import("airflow.models.dag")?
            .getattr("DagModel")?
            .call((), Some(&args))?;
        let timetable = self.value.getattr("timetable")?;
        args.clear();
        args.set_item("dag_model", &model)?;
        let info = timetable.call_method("next_run_info_from_dag_model", (), Some(&args))?;
        if info.is_none() {
            return Ok(None);
        }
        Ok(Some(ScheduleInfo {
            model,
            timetable,
            partition_key: !info.getattr("partition_key")?.is_none(),
            partition_date: !info.getattr("partition_date")?.is_none(),
            info,
        }))
    }
}

impl<'py> ScheduleInfo<'py> {
    pub fn reference(
        self,
        candidate: &Schedule,
        existing: Option<&Run>,
        job_id: i64,
        bundle_version: Option<&str>,
    ) -> PyResult<Reference<'py>> {
        let py = self.info.py();
        let args = PyDict::new(py);
        args.set_item("dag_id", &candidate.dag_id)?;
        if let Some(run) = existing {
            args.set_item("run_id", &run.run_id)?;
            args.set_item("logical_date", datetime(py, run.logical_date.as_deref())?)?;
            args.set_item("run_after", datetime(py, Some(&run.run_after))?)?;
            args.set_item("run_type", &run.run_type)?;
            let interval = match (&run.data_interval_start, &run.data_interval_end) {
                (Some(start), Some(end)) => {
                    Some((datetime(py, Some(start))?, datetime(py, Some(end))?))
                }
                _ => None,
            };
            args.set_item("data_interval", interval)?;
        } else {
            let types = py.import("airflow.utils.types")?;
            let fields = PyDict::new(py);
            fields.set_item(
                "run_type",
                types.getattr("DagRunType")?.getattr("SCHEDULED")?,
            )?;
            fields.set_item("run_after", self.info.getattr("run_after")?)?;
            fields.set_item("data_interval", self.info.getattr("data_interval")?)?;
            fields.set_item("partition_key", py.None())?;
            let id = self
                .timetable
                .call_method("generate_run_id", (), Some(&fields))?;
            fields.del_item("partition_key")?;
            args.update(fields.as_mapping())?;
            args.set_item("run_id", id)?;
            args.set_item("logical_date", self.info.getattr("logical_date")?)?;
            args.set_item("conf", PyDict::new(py))?;
            args.set_item(
                "triggered_by",
                types
                    .getattr("DagRunTriggeredByType")?
                    .getattr("TIMETABLE")?,
            )?;
            args.set_item(
                "state",
                py.import("airflow.utils.state")?
                    .getattr("DagRunState")?
                    .getattr("QUEUED")?,
            )?;
            args.set_item("creating_job_id", job_id)?;
            args.set_item("bundle_version", bundle_version)?;
        }
        let run = py
            .import("airflow.models.dagrun")?
            .getattr("DagRun")?
            .call((), Some(&args))?;
        if existing.is_none() {
            if let Some(version) = &candidate.dag_version_id {
                run.setattr("created_dag_version_id", uuid(py, version)?)?;
            }
            run.setattr("log_template_id", candidate.log_template_id)?;
        }
        Ok(Reference {
            model: self.model,
            run,
        })
    }
}

pub(crate) struct RunFields {
    pub run_id: String,
    pub logical_date: Option<String>,
    pub data_interval_start: Option<String>,
    pub data_interval_end: Option<String>,
    pub run_after: String,
    pub queued_at: Option<String>,
    pub context_carrier: Option<HashMap<String, String>>,
}

pub(crate) struct TaskFields {
    pub task_id: String,
    pub max_tries: i64,
    pub unixname: String,
    pub queue: String,
    pub pool: String,
    pub pool_slots: i64,
    pub priority_weight: i64,
    pub operator: String,
    pub custom_operator_name: Option<String>,
    pub is_stub: bool,
    pub has_config: bool,
    pub nonempty_config: bool,
    pub executor: bool,
    pub display_name: Option<String>,
    pub context_carrier: Option<HashMap<String, String>>,
}

impl Reference<'_> {
    pub fn calculate_dates(&self, dag: &Dag<'_>) -> PyResult<Dates> {
        let args = PyDict::new(self.model.py());
        args.set_item("dag", &dag.value)?;
        args.set_item("reference_run", &self.run)?;
        self.model
            .call_method("calculate_dagrun_date_fields", (), Some(&args))?;
        Ok(Dates {
            next_dagrun: sql_date(&self.model, "next_dagrun")?,
            next_dagrun_data_interval_start: sql_date(
                &self.model,
                "next_dagrun_data_interval_start",
            )?,
            next_dagrun_data_interval_end: sql_date(&self.model, "next_dagrun_data_interval_end")?,
            next_dagrun_create_after: sql_date(&self.model, "next_dagrun_create_after")?,
        })
    }

    pub fn fields(&self) -> PyResult<RunFields> {
        Ok(RunFields {
            run_id: self.run.getattr("run_id")?.extract()?,
            logical_date: sql_date(&self.run, "logical_date")?,
            data_interval_start: sql_date(&self.run, "data_interval_start")?,
            data_interval_end: sql_date(&self.run, "data_interval_end")?,
            run_after: sql_date(&self.run, "run_after")?
                .ok_or_else(|| PyValueError::new_err("missing run_after"))?,
            queued_at: sql_date(&self.run, "queued_at")?,
            context_carrier: self.run.getattr("context_carrier")?.extract()?,
        })
    }

    pub fn in_range(&self, task: &Operator<'_>) -> PyResult<bool> {
        task.in_range(&self.run.getattr("logical_date")?)
    }

    pub fn task_fields(&self, task: &Operator<'_>) -> PyResult<TaskFields> {
        let py = self.run.py();
        let module = py.import("airflow.models.taskinstance")?;
        let args = PyDict::new(py);
        args.set_item("region_index", -1)?;
        args.set_item("region_id", module.getattr("SENTINEL_REGION_ID")?)?;
        args.set_item(
            "dag_version_id",
            self.run.getattr("created_dag_version_id")?,
        )?;
        args.set_item("dag_run", &self.run)?;
        let m = module.getattr("TaskInstance")?.call_method(
            "insert_mapping",
            (self.run.getattr("run_id")?, &task.value),
            Some(&args),
        )?;
        let config = m.get_item("executor_config")?;
        Ok(TaskFields {
            task_id: m.get_item("task_id")?.extract()?,
            max_tries: m.get_item("max_tries")?.extract()?,
            unixname: m.get_item("unixname")?.extract()?,
            queue: m.get_item("queue")?.extract()?,
            pool: m.get_item("pool")?.extract()?,
            pool_slots: m.get_item("pool_slots")?.extract()?,
            priority_weight: m.get_item("priority_weight")?.extract()?,
            operator: m.get_item("operator")?.extract()?,
            custom_operator_name: m.get_item("custom_operator_name")?.extract()?,
            is_stub: m.get_item("is_stub")?.is_truthy()?,
            has_config: !config.is_none(),
            nonempty_config: config.is_truthy()?,
            executor: m.get_item("executor")?.is_truthy()?,
            display_name: m.get_item("_task_display_property_value")?.extract()?,
            context_carrier: m.get_item("context_carrier")?.extract()?,
        })
    }
}

pub(crate) struct TimetableInfo {
    pub periodic: bool,
    pub partitioned: bool,
    pub asset_gated: bool,
    pub asset_triggered: bool,
    pub module: String,
    pub disable_bundle_versioning: bool,
}

impl Dag<'_> {
    pub fn schedule(&self) -> PyResult<TimetableInfo> {
        let timetable = self.value.getattr("timetable")?;
        let t = &timetable;
        Ok(TimetableInfo {
            periodic: flag(t, "periodic")?,
            partitioned: flag(t, "partitioned")?,
            asset_gated: flag(t, "asset_gated")?,
            asset_triggered: flag(t, "asset_triggered")?,
            module: t.get_type().getattr("__module__")?.extract()?,
            disable_bundle_versioning: optional_flag(&self.value, "disable_bundle_versioning")?,
        })
    }
}

pub(crate) struct Constraints {
    pub partial: bool,
    pub timeout: bool,
    pub task_limits: bool,
    pub failure_callback: bool,
    pub success_callback: bool,
    pub max_failures: i64,
}

impl Dag<'_> {
    pub fn constraints(&self) -> PyResult<Constraints> {
        let t = &self.value;
        Ok(Constraints {
            partial: flag(t, "partial")?,
            timeout: !t.getattr("dagrun_timeout")?.is_none(),
            task_limits: optional_flag(t, "has_task_concurrency_limits")?,
            failure_callback: flag(t, "has_on_failure_callback")?,
            success_callback: flag(t, "has_on_success_callback")?,
            max_failures: t.getattr("max_consecutive_failed_dag_runs")?.extract()?,
        })
    }
}

pub(crate) struct Dependencies {
    pub depends_on_past: bool,
    pub wait_for_downstream: bool,
    pub wait_for_past_depends_before_skipping: bool,
    pub inherits_from_skipmixin: bool,
    pub can_skip_downstream: bool,
    pub is_empty: bool,
    pub inlets: bool,
    pub outlets: bool,
    pub start_from_trigger: bool,
    pub on_failure_fail_dagrun: bool,
    pub setup: bool,
    pub teardown: bool,
    pub dag_limit: bool,
    pub run_limit: bool,
    pub executor: bool,
    pub start_trigger_args: bool,
    pub default_deps: bool,
    pub trigger_rule: String,
    pub callbacks: bool,
    pub downstream: bool,
    pub id: String,
    pub parents: Vec<String>,
}

impl Operator<'_> {
    pub fn dependencies(&self) -> PyResult<Dependencies> {
        let t = &self.value;
        let default = t
            .py()
            .import("airflow.serialization.definitions.baseoperator")?
            .getattr("DEFAULT_OPERATOR_DEPS")?;
        let rule = t.getattr("trigger_rule")?;
        let mut parents: Vec<String> = t
            .getattr("upstream_task_ids")?
            .try_iter()?
            .map(|v| v?.extract())
            .collect::<PyResult<_>>()?;
        parents.sort();
        let mut callbacks = false;
        for event in ["execute", "failure", "retry", "skipped", "success"] {
            callbacks |= flag(t, &format!("has_on_{event}_callback"))?;
        }
        Ok(Dependencies {
            depends_on_past: flag(t, "depends_on_past")?,
            wait_for_downstream: flag(t, "wait_for_downstream")?,
            wait_for_past_depends_before_skipping: flag(
                t,
                "wait_for_past_depends_before_skipping",
            )?,
            inherits_from_skipmixin: flag(t, "inherits_from_skipmixin")?,
            can_skip_downstream: flag(t, "_can_skip_downstream")?,
            is_empty: flag(t, "_is_empty")?,
            inlets: flag(t, "inlets")?,
            outlets: flag(t, "outlets")?,
            start_from_trigger: flag(t, "start_from_trigger")?,
            on_failure_fail_dagrun: flag(t, "on_failure_fail_dagrun")?,
            setup: flag(t, "is_setup")?,
            teardown: flag(t, "is_teardown")?,
            dag_limit: !t.getattr("max_active_tis_per_dag")?.is_none(),
            run_limit: !t.getattr("max_active_tis_per_dagrun")?.is_none(),
            executor: !t.getattr("executor")?.is_none(),
            start_trigger_args: !t.getattr("start_trigger_args")?.is_none(),
            default_deps: t.getattr("deps")?.eq(default)?,
            trigger_rule: if rule.hasattr("value")? {
                rule.getattr("value")?.extract()?
            } else {
                rule.extract()?
            },
            callbacks,
            downstream: flag(t, "downstream_task_ids")?,
            id: t.getattr("task_id")?.extract()?,
            parents,
        })
    }

    fn in_range(&self, date: &Object<'_>) -> PyResult<bool> {
        if date.is_none() {
            return Ok(true);
        }
        let start = self.value.getattr("start_date")?;
        let end = self.value.getattr("end_date")?;
        Ok((start.is_none() || !date.lt(start)?) && (end.is_none() || !date.gt(end)?))
    }
}

impl Inputs<'_> {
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
