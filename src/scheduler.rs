use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::compat::scheduler::Inputs;
use crate::executor::{self, Executor, Workload};

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;

use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior, named_params, params,
};
use serde_json::{Value, json};

pub(crate) fn is_core_scheduling_class(path: &str) -> bool {
    path.starts_with("airflow.timetables.") || path.starts_with("airflow.partition_mappers.")
}

const RUN_COLUMNS: &str = "r.id AS id, r.dag_id AS dag_id, r.run_id AS run_id,
    r.run_type AS run_type, r.backfill_id AS backfill_id,
    r.created_dag_version_id AS created_dag_version_id,
    r.bundle_version AS bundle_version, r.logical_date AS logical_date,
    r.data_interval_start AS data_interval_start,
    r.data_interval_end AS data_interval_end, r.run_after AS run_after,
    r.triggered_by AS triggered_by,
    d.timetable_type AS timetable_type, d.timetable_partitioned AS timetable_partitioned,
    d.timetable_asset_gated AS timetable_asset_gated,
    d.asset_expression AS asset_expression, d.deadline AS deadline";

const DAG_COLUMNS: &str = "d.dag_id AS dag_id, d.bundle_version AS bundle_version,
    d.timetable_type AS timetable_type, d.next_dagrun AS next_dagrun,
    d.next_dagrun_data_interval_start AS next_dagrun_data_interval_start,
    d.next_dagrun_data_interval_end AS next_dagrun_data_interval_end,
    d.next_dagrun_create_after AS next_dagrun_create_after,
    d.max_active_runs AS max_active_runs, d.timetable_partitioned AS timetable_partitioned,
    d.timetable_asset_gated AS timetable_asset_gated,
    d.asset_expression AS asset_expression, d.deadline AS deadline,
    d.allowed_run_types AS allowed_run_types,
    d.has_task_concurrency_limits AS has_task_concurrency_limits";

const TASK_COLUMNS: &str = "t.id AS id, t.task_id AS task_id, t.dag_id AS dag_id,
    t.run_id AS run_id, t.try_number AS try_number, t.dag_version_id AS dag_version_id,
    t.region_index AS region_index,
    t.context_carrier AS context_carrier, t.queue AS queue,
    t.pool_slots AS pool_slots, t.priority_weight AS priority_weight,
    d.bundle_name AS bundle_name, d.relative_fileloc AS relative_fileloc,
    r.logical_date AS logical_date, r.run_after AS run_after,
    r.data_interval_start AS data_interval_start, r.data_interval_end AS data_interval_end,
    r.bundle_version AS bundle_version, dv.bundle_version AS version_bundle_version,
    dv.version_data AS version_data";

const NATIVE_TASK_REQUIREMENTS: &str = "NOT coalesce(d.has_task_concurrency_limits, 0)
    AND t.executor IS NULL AND t.dag_version_id IS NOT NULL
    AND dv.id IS NOT NULL
    AND (t.region_id = :sentinel_region OR t.region_id IS NULL)
    AND t.region_index = -1 AND r.backfill_id IS NULL
    AND (r.run_type = 'manual' OR (
        r.run_type = 'scheduled' AND r.triggered_by = 'TIMETABLE'
        AND (coalesce(r.bundle_version,'') != '' OR (d.timetable_type IN ('CronDataIntervalTimetable', 'CronTriggerTimetable',
            'DeltaDataIntervalTimetable', 'DeltaTriggerTimetable')
        AND d.timetable_partitioned = 0 AND d.timetable_asset_gated = 0
        AND d.asset_expression IS NULL AND d.deadline IS NULL))
    ))
    AND coalesce(t.operator, '') != 'LoopGateOperator'
    AND t.queue = 'default' AND t.external_executor_id IS NULL
    AND (t.executor_config IS NULL OR t.executor_config IN (X'80047D942E', X'80057D942E'))
    AND t.pool_slots > 0
    AND t.next_method IS NULL AND t.next_kwargs IS NULL
    AND t.trigger_id IS NULL
    AND NOT coalesce(d.fail_fast, 0)";

// Airflow stores the empty executor configuration as a protocol 5 pickle.
pub(crate) const EMPTY_EXECUTOR_CONFIG: &[u8] = b"\x80\x05}\x94.";

const SENTINEL_REGION: &str = "00000000000000000000000000000000";

const UNFINISHED_TASK_STATES_SQL: &str = "'scheduled', 'queued', 'running', 'restarting',
    'up_for_retry', 'up_for_reschedule', 'deferred', 'awaiting_input'";

fn sql_error(error: rusqlite::Error) -> PyErr {
    PyRuntimeError::new_err(error.to_string())
}

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

struct Timetable {
    timetable_type: Option<String>,
    timetable_partitioned: bool,
    timetable_asset_gated: bool,
    deadline: Option<String>,
    asset_expression: Option<String>,
}

impl Timetable {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            timetable_type: row.get("timetable_type")?,
            timetable_partitioned: row.get("timetable_partitioned")?,
            timetable_asset_gated: row.get("timetable_asset_gated")?,
            deadline: row.get("deadline")?,
            asset_expression: row.get("asset_expression")?,
        })
    }

    fn plain(&self) -> bool {
        !self.timetable_partitioned
            && !self.timetable_asset_gated
            && self.deadline.is_none()
            && self.asset_expression.is_none()
    }

    fn periodic(&self) -> bool {
        self.plain()
            && matches!(
                self.timetable_type.as_deref(),
                Some(
                    "CronDataIntervalTimetable"
                        | "CronTriggerTimetable"
                        | "DeltaDataIntervalTimetable"
                        | "DeltaTriggerTimetable"
                )
            )
    }
}

pub(crate) struct Run {
    pub id: i64,
    pub dag_id: String,
    pub run_id: String,
    pub run_type: String,
    pub backfill_id: Option<i64>,
    pub created_dag_version_id: Option<String>,
    pub bundle_version: Option<String>,
    pub logical_date: Option<String>,
    pub data_interval_start: Option<String>,
    pub data_interval_end: Option<String>,

    pub triggered_by: Option<String>,
    timetable: Timetable,
}

impl Run {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            dag_id: row.get("dag_id")?,
            run_id: row.get("run_id")?,
            run_type: row.get("run_type")?,
            backfill_id: row.get("backfill_id")?,
            created_dag_version_id: row.get("created_dag_version_id")?,
            bundle_version: row.get("bundle_version")?,
            logical_date: row.get("logical_date")?,
            data_interval_start: row.get("data_interval_start")?,
            data_interval_end: row.get("data_interval_end")?,

            triggered_by: row.get("triggered_by")?,
            timetable: Timetable::read(row)?,
        })
    }
}

pub(crate) struct Schedule {
    pub dag_id: String,
    pub bundle_version: Option<String>,
    pub dag_version_id: Option<String>,
    pub max_active_runs: Option<i64>,
    pub log_template_id: Option<i64>,
    pub allowed_run_types: Option<String>,
    pub has_task_concurrency_limits: bool,
    timetable: Timetable,
    pub dates: Dates,
}

impl Schedule {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            dag_id: row.get("dag_id")?,
            bundle_version: row.get("bundle_version")?,
            dag_version_id: row.get("dag_version_id")?,
            max_active_runs: row.get("max_active_runs")?,
            log_template_id: row.get("log_template_id")?,
            allowed_run_types: row.get("allowed_run_types")?,
            has_task_concurrency_limits: row.get("has_task_concurrency_limits")?,
            timetable: Timetable::read(row)?,
            dates: Dates::read(row)?,
        })
    }
}

pub(crate) struct Dates {
    pub next_dagrun: Option<String>,
    pub next_dagrun_data_interval_start: Option<String>,
    pub next_dagrun_data_interval_end: Option<String>,
    pub next_dagrun_create_after: Option<String>,
}

impl Dates {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            next_dagrun: row.get("next_dagrun")?,
            next_dagrun_data_interval_start: row.get("next_dagrun_data_interval_start")?,
            next_dagrun_data_interval_end: row.get("next_dagrun_data_interval_end")?,
            next_dagrun_create_after: row.get("next_dagrun_create_after")?,
        })
    }
}

pub(crate) struct Task {
    pub id: String,
    pub task_id: String,
    pub dag_id: String,
    pub run_id: String,
    pub dag_version_id: Option<String>,
    pub context_carrier: Option<String>,
    pub queue: String,
    pub bundle_name: String,
    pub relative_fileloc: Option<String>,
    pub logical_date: Option<String>,
    pub run_after: String,
    pub data_interval_start: Option<String>,
    pub data_interval_end: Option<String>,
    pub bundle_version: Option<String>,
    pub version_bundle_version: Option<String>,
    pub version_data: Option<String>,
    pub try_number: i64,
    pub pool_slots: i64,
    pub priority_weight: Option<i64>,
}

impl Task {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            task_id: row.get("task_id")?,
            dag_id: row.get("dag_id")?,
            run_id: row.get("run_id")?,
            dag_version_id: row.get("dag_version_id")?,
            context_carrier: row.get("context_carrier")?,
            queue: row.get("queue")?,
            bundle_name: row.get("bundle_name")?,
            relative_fileloc: row.get("relative_fileloc")?,
            logical_date: row.get("logical_date")?,
            run_after: row.get("run_after")?,
            data_interval_start: row.get("data_interval_start")?,
            data_interval_end: row.get("data_interval_end")?,
            bundle_version: row.get("bundle_version")?,
            version_bundle_version: row.get("version_bundle_version")?,
            version_data: row.get("version_data")?,
            try_number: row.get("try_number")?,
            pool_slots: row.get("pool_slots")?,
            priority_weight: row.get("priority_weight")?,
        })
    }
}

pub fn status(database: &Path) -> rusqlite::Result<Value> {
    // Prefix relative paths so SQLite treats names like `file:metadata.db` literally.
    let path = Path::new(".").join(database);
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // One SQLite statement sees a consistent snapshot of both tables.
    connection.query_row(
        "SELECT
            (SELECT count(*) FROM dag_run WHERE state = 'queued'),
            (SELECT count(*) FROM dag_run WHERE state = 'running'),
            (SELECT count(*) FROM task_instance WHERE working_set IS TRUE AND state = 'scheduled'),
            (SELECT count(*) FROM task_instance WHERE working_set IS TRUE AND state = 'queued'),
            (SELECT count(*) FROM task_instance WHERE working_set IS TRUE AND state = 'running'),
            (SELECT count(*) FROM task_instance WHERE working_set IS TRUE AND state = 'up_for_retry'),
            (SELECT count(*) FROM task_instance WHERE working_set IS TRUE AND state = 'restarting'),
            (SELECT count(*) FROM task_instance WHERE working_set IS TRUE AND state = 'up_for_reschedule'),
            (SELECT count(*) FROM task_instance WHERE working_set IS TRUE AND state = 'deferred'),
            (SELECT count(*) FROM task_instance WHERE working_set IS TRUE AND state = 'awaiting_input'),
            (SELECT count(*) FROM task_instance WHERE working_set IS TRUE AND state IS NULL)",
        [],
        |row| {
            Ok(json!({
                "dag_runs": {
                    "queued": row.get::<_, u64>(0)?,
                    "running": row.get::<_, u64>(1)?,
                },
                "task_instances": {
                    "scheduled": row.get::<_, u64>(2)?,
                    "queued": row.get::<_, u64>(3)?,
                    "running": row.get::<_, u64>(4)?,
                    "up_for_retry": row.get::<_, u64>(5)?,
                    "restarting": row.get::<_, u64>(6)?,
                    "up_for_reschedule": row.get::<_, u64>(7)?,
                    "deferred": row.get::<_, u64>(8)?,
                    "awaiting_input": row.get::<_, u64>(9)?,
                    "no_state": row.get::<_, u64>(10)?,
                }
            }))
        },
    )
}

#[pyclass(unsendable)]
pub(crate) struct NativeScheduler {
    connection: Connection,
    executor: Executor,
}

#[pymethods]
impl NativeScheduler {
    #[new]
    fn new(database: PathBuf) -> PyResult<Self> {
        let path = Path::new(".").join(&database);
        let connection = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
        .map_err(sql_error)?;
        crate::dag_store::register_reader(&connection).map_err(sql_error)?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(sql_error)?;
        connection
            .execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")
            .map_err(sql_error)?;
        let executor = Executor::new(path.canonicalize().map_err(executor::error)?);
        Ok(Self {
            connection,
            executor,
        })
    }

    fn active_task(&self) -> PyResult<Option<String>> {
        executor::active_task(&self.connection).map_err(sql_error)
    }

    fn wait_for_task(&mut self) -> PyResult<()> {
        self.executor.wait(&mut self.connection)
    }
}

impl NativeScheduler {
    /// Admit scheduled runs and dispatch ready work in separate SQLite transactions.
    fn run_iteration(&mut self, inputs: &Inputs<'_>, job_id: i64, now: &str) -> PyResult<usize> {
        let lease = self.executor.available(&mut self.connection)?;
        let pending_assets: bool = self
            .connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM asset_dag_run_queue LIMIT 1)",
                [],
                |row| row.get(0),
            )
            .map_err(sql_error)?;
        if pending_assets {
            return Err(PyValueError::new_err(
                "asset runs are unsupported by the native scheduler",
            ));
        }

        let status = self.create_scheduled_runs(inputs, job_id, now)?;
        match status.as_str() {
            "fallback" => {
                return Err(PyValueError::new_err(
                    "unsupported DAG or run in native scheduler",
                ));
            }
            "locked" => return Ok(0),
            _ => {}
        }

        let (status, _) = self.claim_dag_runs(inputs.run_limit, now)?;
        match status.as_str() {
            "fallback" => {
                return Err(PyValueError::new_err(
                    "unsupported DAG or run in native scheduler",
                ));
            }
            "locked" => return Ok(0),
            _ => {}
        }

        let delegate = match self.schedule_dependencies(inputs, inputs.run_limit, job_id, now)? {
            Some(delegate) => delegate,
            None => return Ok(0),
        };
        if !delegate.is_empty() {
            return Err(PyValueError::new_err(format!(
                "unsupported DAG runs: {delegate:?}"
            )));
        }
        let Some(lease) = lease else {
            return Ok(0);
        };
        let (status, count) = self.claim_task(inputs, 1, job_id, now, lease)?;
        match status.as_str() {
            "fallback" => Err(PyValueError::new_err("unsupported task workload")),
            "locked" => Ok(0),
            _ => Ok(count),
        }
    }

    /// Rebuild the single executor slot from a queued row left by a dead job.
    fn recover_queued_workloads(
        &mut self,
        inputs: &Inputs<'_>,
        job_id: i64,
        limit: i64,
        stale_before: &str,
    ) -> PyResult<Option<usize>> {
        let Some(lease) = self.executor.available(&mut self.connection)? else {
            return Ok(Some(0));
        };

        let transaction = match self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
        {
            Ok(transaction) => transaction,
            Err(error) if is_busy(&error) => return Ok(Some(0)),
            Err(error) => return Err(sql_error(error)),
        };
        transaction
            .execute(
                "UPDATE job SET state = 'failed'
                WHERE job_type = 'SchedulerJob' AND state = 'running'
                    AND latest_heartbeat < ?1",
                params![stale_before],
            )
            .map_err(sql_error)?;
        let sql = format!(
            "SELECT {TASK_COLUMNS},
                t.queued_by_job_id AS previous_job_id,
                coalesce(t.state = 'queued' AND (
                    (t.external_executor_id IS NOT NULL AND EXISTS (
                        SELECT 1 FROM log AS l WHERE l.task_instance_id = t.id
                            AND l.event = 'queued'
                            AND json_extract(l.extra, '$.executor_id') = t.external_executor_id))
                    OR {NATIVE_TASK_REQUIREMENTS}
                ), 0) AS supported
            FROM task_instance AS t
            JOIN dag_run AS r ON r.dag_id = t.dag_id AND r.run_id = t.run_id
            JOIN dag AS d ON d.dag_id = t.dag_id
            JOIN job AS j ON j.id = t.queued_by_job_id
            LEFT JOIN dag_version AS dv ON dv.id = r.created_dag_version_id
            WHERE t.working_set IS TRUE AND t.state IN ('queued', 'running', 'restarting')
                AND r.state = 'running'
                AND coalesce(j.state, '') != 'running' AND j.id != :job_id
            ORDER BY supported, t.queued_dttm, t.id
            LIMIT 1"
        );
        let candidate = {
            let mut statement = transaction.prepare(&sql).map_err(sql_error)?;
            let rows = statement
                .query_map(
                    named_params! {":job_id": job_id, ":sentinel_region": SENTINEL_REGION},
                    |row| {
                        if row.get::<_, bool>("supported")? {
                            let dto = Task::read(row)?;
                            Ok(Some((dto, row.get::<_, i64>("previous_job_id")?)))
                        } else {
                            Ok(None)
                        }
                    },
                )
                .map_err(sql_error)?;
            rows.into_iter().next().transpose().map_err(sql_error)?
        };
        let Some(candidate) = candidate else {
            transaction.commit().map_err(sql_error)?;
            return Ok(Some(0));
        };
        // Reject the batch if any attempt falls outside native recovery.
        let Some((dto, previous_job_id)) = candidate else {
            return Ok(None);
        };
        if limit <= 0 {
            transaction.commit().map_err(sql_error)?;
            return Ok(Some(0));
        }
        let Some(workload) = prepare_workload(inputs, &transaction, &dto)? else {
            return Ok(None);
        };
        let updated = transaction
            .execute(
                "UPDATE task_instance SET queued_by_job_id = ?1 WHERE id = ?2",
                params![job_id, workload.id],
            )
            .map_err(sql_error)?;
        if updated != 1 {
            transaction.commit().map_err(sql_error)?;
            return Ok(Some(0));
        }
        workload
            .reserve(&transaction, job_id, Some(previous_job_id))
            .map_err(sql_error)?;
        transaction.commit().map_err(sql_error)?;
        Ok(Some(usize::from(self.launch(workload, lease)?)))
    }

    fn launch(&mut self, workload: Workload, lease: File) -> PyResult<bool> {
        if let Err(err) = self.executor.launch(workload, lease) {
            eprintln!("Could not launch native task supervisor: {err}");
            self.executor.available(&mut self.connection)?;
            return Ok(false);
        }
        Ok(true)
    }

    fn create_scheduled_runs(
        &mut self,
        inputs: &Inputs<'_>,
        job_id: i64,
        now: &str,
    ) -> PyResult<String> {
        if !inputs.create_runs {
            return Ok("committed".into());
        }

        let transaction = match self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
        {
            Ok(transaction) => transaction,
            Err(error) if is_busy(&error) => return Ok("locked".into()),
            Err(error) => return Err(sql_error(error)),
        };
        let sql = format!(
            "SELECT {DAG_COLUMNS}, dv.id AS dag_version_id,
                (SELECT max(id) FROM log_template) AS log_template_id
             FROM dag AS d
             LEFT JOIN dag_version AS dv ON dv.id = (
                 SELECT id FROM dag_version AS v WHERE v.dag_id = d.dag_id
                 ORDER BY v.version_number DESC LIMIT 1)
             LEFT JOIN (
                 SELECT dag_id, count(*) AS num_running FROM dag_run
                 WHERE state IN ('queued', 'running') AND run_type != 'backfill'
                 GROUP BY dag_id) AS a ON a.dag_id = d.dag_id
             WHERE d.is_paused = 0 AND d.is_draining = 0 AND d.is_stale = 0
                 AND d.has_import_errors = 0 AND d.next_dagrun IS NOT NULL
                 AND d.next_dagrun_create_after IS NOT NULL
                 AND d.next_dagrun_create_after <= ?1
                 AND coalesce(d.exceeds_max_non_backfill, 0) = 0
                 AND coalesce(a.num_running, 0) < coalesce(d.max_active_runs, 0)
             ORDER BY d.next_dagrun_create_after, d.dag_id LIMIT ?2"
        );

        let candidates = transaction
            .prepare(&sql)
            .map_err(sql_error)?
            .query_map(params![now, inputs.create_limit], Schedule::read)
            .map_err(sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_error)?;
        for candidate in candidates {
            let dag_id = &candidate.dag_id;
            let max = candidate.max_active_runs.unwrap_or_default();
            let Some(prepared) = prepare_scheduled_run(inputs, &transaction, &candidate, now)?
            else {
                return Ok("fallback".into());
            };
            let next = prepared.dates;
            if let Some(run) = prepared.run {
                let trace = uuid::Uuid::now_v7().simple().to_string();
                let d = &candidate.dates;
                let logical = date(d.next_dagrun.as_deref().ok_or_else(invalid)?)?;
                transaction
                    .execute(
                        "INSERT INTO dag_run (
                        dag_id, queued_at, logical_date, data_interval_start,
                        data_interval_end, run_after, state, run_id, creating_job_id,
                        run_type, triggered_by, conf, log_template_id, created_at,
                        updated_at, clear_number, bundle_version, context_carrier,
                        created_dag_version_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                        ?13, ?14, ?15, 0, ?16, ?17, ?18)",
                        params![
                            dag_id,
                            now,
                            d.next_dagrun,
                            d.next_dagrun_data_interval_start,
                            d.next_dagrun_data_interval_end,
                            d.next_dagrun_create_after,
                            "queued",
                            run,
                            job_id,
                            "scheduled",
                            "TIMETABLE",
                            "{}",
                            candidate.log_template_id.unwrap_or_default(),
                            now,
                            now,
                            prepared.bundle_version,
                            carrier_json(&trace),
                            candidate.dag_version_id,
                        ],
                    )
                    .map_err(sql_error)?;
                for (id, task) in &prepared.dag.tasks {
                    if !task.in_range(logical) {
                        continue;
                    }
                    transaction
                        .execute(
                            "INSERT INTO task_instance (
                            id, task_id, dag_id, run_id, region_index, region_id,
                            try_number, max_tries, working_set, hostname, unixname,
                            queue, pool, pool_slots, priority_weight, operator,
                            custom_operator_name, is_stub, executor_config,
                            task_display_name, dag_version_id, context_carrier)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?10, ?11,
                            ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                            params![
                                uuid::Uuid::now_v7().simple().to_string(),
                                id,
                                dag_id,
                                run,
                                -1,
                                SENTINEL_REGION,
                                0,
                                task.retries.unwrap_or(0),
                                "",
                                inputs.user,
                                task.queue.as_deref().unwrap_or("default"),
                                task.pool.as_deref().unwrap_or("default_pool"),
                                task.pool_slots.unwrap_or(1),
                                prepared.dag.weight(id)?,
                                task.task_type,
                                task._operator_name.as_ref().unwrap_or(&task.task_type),
                                task.is_stub,
                                EMPTY_EXECUTOR_CONFIG,
                                task._task_display_name.as_ref().unwrap_or(id),
                                candidate.dag_version_id,
                                carrier_json(&trace),
                            ],
                        )
                        .map_err(sql_error)?;
                }
            }
            let active: i64 = transaction
                .query_row(
                    "SELECT count(*) FROM dag_run WHERE dag_id = ?1
                        AND run_type != 'backfill' AND state IN ('queued', 'running')",
                    params![dag_id],
                    |row| row.get(0),
                )
                .map_err(sql_error)?;
            let exceeds = max <= 0 || active >= max;
            transaction
                .execute(
                    "UPDATE dag SET next_dagrun = ?1,
                        next_dagrun_data_interval_start = ?2,
                        next_dagrun_data_interval_end = ?3,
                        next_dagrun_create_after = ?4,
                        exceeds_max_non_backfill = ?5
                     WHERE dag_id = ?6",
                    params![
                        next.next_dagrun,
                        next.next_dagrun_data_interval_start,
                        next.next_dagrun_data_interval_end,
                        next.next_dagrun_create_after,
                        exceeds,
                        dag_id,
                    ],
                )
                .map_err(sql_error)?;
        }
        transaction.commit().map_err(sql_error)?;
        Ok("committed".into())
    }

    fn claim_dag_runs(&mut self, limit: i64, now: &str) -> PyResult<(String, usize)> {
        let transaction = match self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
        {
            Ok(transaction) => transaction,
            Err(error) if is_busy(&error) => return Ok(("locked".into(), 0)),
            Err(error) => return Err(sql_error(error)),
        };

        let sql = format!(
            "WITH running AS (
                SELECT dag_id, backfill_id, count(*) AS num_running
                FROM dag_run WHERE state = 'running'
                GROUP BY dag_id, backfill_id
            )
            SELECT {RUN_COLUMNS}
            FROM dag_run AS r
            JOIN dag AS d ON d.dag_id = r.dag_id AND d.is_paused = 0 AND d.is_stale = 0
            LEFT JOIN backfill_dag_run AS bdr
                ON bdr.dag_run_id = r.id AND bdr.backfill_id = r.backfill_id
            LEFT JOIN backfill AS b ON b.id = bdr.backfill_id
            LEFT JOIN running AS a
                ON a.dag_id = r.dag_id
                AND coalesce(a.backfill_id, -1) = coalesce(r.backfill_id, -1)
            WHERE r.state = 'queued' AND r.run_after <= CURRENT_TIMESTAMP
                AND coalesce(a.num_running, 0) < coalesce(b.max_active_runs, d.max_active_runs)
                AND coalesce(b.is_paused, 0) = 0
            ORDER BY bdr.sort_ordinal, r.last_scheduling_decision, a.num_running, r.run_after
            LIMIT ?1"
        );
        let candidates = {
            let mut statement = transaction.prepare(&sql).map_err(sql_error)?;
            let rows = statement.query_map([limit], Run::read).map_err(sql_error)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(sql_error)?
        };
        if candidates.is_empty() {
            transaction.commit().map_err(sql_error)?;
            return Ok(("committed".into(), 0));
        }

        for candidate in &candidates {
            if !candidate.claimable() {
                return Ok(("fallback".into(), 0));
            }
        }

        let mut claimed = 0;
        for candidate in candidates {
            let id: i64 = candidate.id;
            let updated = match transaction.execute(
                "UPDATE dag_run AS r
                SET state = 'running', start_date = ?1, end_date = NULL, updated_at = ?2
                WHERE r.id = ?3 AND r.state = 'queued'
                    AND r.run_type IN ('manual', 'scheduled')
                    AND r.backfill_id IS NULL
                    AND (
                        SELECT count(*) FROM dag_run AS a
                        WHERE a.dag_id = r.dag_id AND a.backfill_id IS NULL AND a.state = 'running'
                    ) < (SELECT d.max_active_runs FROM dag AS d WHERE d.dag_id = r.dag_id)",
                params![now, now, id],
            ) {
                Ok(updated) => updated,
                Err(error) if is_busy(&error) => return Ok(("locked".into(), 0)),
                Err(error) => return Err(sql_error(error)),
            };
            if updated != 1 {
                continue;
            }
            claimed += 1;
        }

        transaction.commit().map_err(sql_error)?;
        Ok(("committed".into(), claimed))
    }

    fn schedule_dependencies(
        &mut self,
        inputs: &Inputs<'_>,
        limit: i64,
        job_id: i64,
        now: &str,
    ) -> PyResult<Option<Vec<i64>>> {
        let transaction = match self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
        {
            Ok(transaction) => transaction,
            Err(error) if is_busy(&error) => return Ok(None),
            Err(error) => return Err(sql_error(error)),
        };
        let sql = format!(
            "SELECT {RUN_COLUMNS} FROM dag_run AS r
             JOIN dag AS d ON d.dag_id = r.dag_id
             WHERE r.state = 'running' AND d.is_paused = 0 AND d.is_stale = 0
                 AND r.run_after <= CURRENT_TIMESTAMP
             ORDER BY r.last_scheduling_decision IS NOT NULL,
                 r.last_scheduling_decision, r.run_after
             LIMIT ?1"
        );
        let candidates = {
            let mut statement = transaction.prepare(&sql).map_err(sql_error)?;
            let rows = statement.query_map([limit], Run::read).map_err(sql_error)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(sql_error)?
        };
        if candidates.is_empty() {
            transaction.commit().map_err(sql_error)?;
            return Ok(Some(Vec::new()));
        }
        let mut delegate = Vec::new();
        'runs: for dto in candidates {
            let run_id = dto.id;
            let Some(graph) = dependency_graph(inputs, &transaction, &dto)? else {
                delegate.push(run_id);
                continue;
            };
            let dag_id = dto.dag_id;
            let run_name = dto.run_id;
            let version = dto.created_dag_version_id;
            let tis = dependency_tis(&transaction, &dag_id, &run_name)?;
            let mut ti_states = HashMap::new();
            let mut propagatable = Vec::new();
            let mut premature = Vec::new();
            for ti in &tis {
                ti_states.insert(ti.task_id.clone(), ti.state.clone());
                let up_for_retry = ti.state.as_deref() == Some("up_for_retry");
                if up_for_retry && ti.retry_at.is_none() {
                    delegate.push(run_id);
                    continue 'runs;
                }
                let due_retry = up_for_retry
                    && ti
                        .retry_at
                        .as_deref()
                        .is_some_and(|retry_at| retry_at <= now);
                if ti.state.is_none() || due_retry {
                    propagatable.push((ti.id.clone(), ti.task_id.clone()));
                } else if up_for_retry {
                    premature.push((ti.id.clone(), ti.task_id.clone()));
                }
            }
            // A mapped placeholder is safe only while waiting for its inputs.
            // Never dispatch it or finalize a run whose callbacks we cannot invoke.
            if graph.mapped.iter().any(|id| {
                ti_states.get(id) != Some(&None)
                    || graph.upstreams[id].iter().all(|parent| {
                        ti_states.get(parent).and_then(|v| v.as_deref()) == Some("success")
                    })
            }) || graph.callbacks
                && ti_states
                    .values()
                    .any(|s| !matches!(s.as_deref(), None | Some("scheduled")))
            {
                return Err(invalid());
            }
            let mut success = HashSet::new();
            let mut success_states = HashSet::new();
            let mut failed_states = HashSet::new();
            let mut unfinished_ids = HashSet::new();
            let mut ready = Vec::new();
            let mut unsupported = tis.is_empty();
            let mut finished = true;
            let mut seen = HashSet::new();
            for ti in tis {
                let task_id = ti.task_id;
                if !seen.insert(task_id.clone()) || !graph.upstreams.contains_key(&task_id) {
                    unsupported = true;
                    break;
                }
                if ti.region_index != -1
                    || ti
                        .region_id
                        .as_deref()
                        .is_some_and(|id| id != SENTINEL_REGION)
                    || ti.dag_version_id != version
                {
                    unsupported = true;
                    break;
                }
                match ti.state.as_deref() {
                    Some("success") => {
                        success.insert(task_id.clone());
                        success_states.insert(task_id);
                    }
                    Some("skipped") => {
                        success_states.insert(task_id);
                    }
                    Some("failed") | Some("upstream_failed") => {
                        failed_states.insert(task_id);
                    }
                    Some("scheduled") | Some("queued") | Some("running") => {
                        unfinished_ids.insert(ti.id.clone());
                        finished = false;
                    }
                    None => {
                        unfinished_ids.insert(ti.id.clone());
                        finished = false;
                        ready.push((ti.id, task_id));
                    }
                    Some("up_for_retry") => match ti.retry_at.as_deref() {
                        None => {
                            unsupported = true;
                            break;
                        }
                        Some(retry_at) if retry_at <= now => {
                            unfinished_ids.insert(ti.id.clone());
                            finished = false;
                            ready.push((ti.id, task_id));
                        }
                        Some(_) => {
                            unfinished_ids.insert(ti.id.clone());
                            finished = false;
                        }
                    },
                    _ => {
                        unsupported = true;
                        break;
                    }
                }
            }
            if unsupported
                || graph
                    .upstreams
                    .keys()
                    .any(|task_id| !seen.contains(task_id))
            {
                delegate.push(run_id);
                continue;
            }
            let propagatable_progress = propagatable.iter().any(|(_, task_id)| {
                let parents = &graph.upstreams[task_id];
                parents.iter().any(|parent| {
                    matches!(
                        ti_states.get(parent).and_then(|state| state.as_deref()),
                        Some("failed" | "upstream_failed" | "skipped")
                    )
                })
            });
            let premature_only = propagatable.is_empty() || !propagatable_progress;
            if premature_only {
                let mut propagation_candidates = propagatable.clone();
                propagation_candidates.extend(premature);
                let mut changed = true;
                while changed {
                    changed = false;
                    for (id, task_id) in &propagation_candidates {
                        if ti_states
                            .get(task_id)
                            .and_then(|state| state.as_deref())
                            .is_some_and(|state| {
                                matches!(
                                    state,
                                    "success" | "failed" | "upstream_failed" | "skipped"
                                )
                            })
                        {
                            continue;
                        }
                        let parents = &graph.upstreams[task_id];
                        let failed = parents.iter().any(|parent| {
                            matches!(
                                ti_states.get(parent).and_then(|state| state.as_deref()),
                                Some("failed" | "upstream_failed")
                            )
                        });
                        let skipped = !failed
                            && parents.iter().all(|parent| {
                                matches!(
                                    ti_states.get(parent).and_then(|state| state.as_deref()),
                                    Some("success" | "skipped")
                                )
                            })
                            && parents.iter().any(|parent| {
                                ti_states.get(parent).and_then(|state| state.as_deref())
                                    == Some("skipped")
                            });
                        let Some(state) = (if failed {
                            Some("upstream_failed")
                        } else if skipped {
                            Some("skipped")
                        } else {
                            None
                        }) else {
                            continue;
                        };
                        let updated = match transaction.execute(
                            "UPDATE task_instance AS t
                             SET state = ?1, start_date = coalesce(t.start_date, ?2),
                                 end_date = coalesce(t.end_date, ?2),
                                 duration = (julianday(coalesce(t.end_date, ?2))
                                     - julianday(coalesce(t.start_date, ?2))) * 86400.0,
                                 retry_reason = NULL, retry_delay_override = NULL,
                                 retry_at = NULL, updated_at = ?2
                              WHERE t.id = ?3 AND t.working_set IS TRUE
                                  AND (t.state IS NULL OR t.state = 'up_for_retry')
                                  AND EXISTS (
                                     SELECT 1 FROM dag_run AS r
                                     WHERE r.id = ?4 AND r.state = 'running'
                                         AND r.dag_id = t.dag_id AND r.run_id = t.run_id
                                 )",
                            params![state, now, id, run_id],
                        ) {
                            Ok(updated) => updated,
                            Err(error) if is_busy(&error) => return Ok(None),
                            Err(error) => return Err(sql_error(error)),
                        };
                        if updated != 1 {
                            return Ok(None);
                        }
                        ti_states.insert(task_id.clone(), Some(state.to_string()));
                        match state {
                            "upstream_failed" => {
                                failed_states.insert(task_id.clone());
                                success_states.remove(task_id);
                            }
                            "skipped" => {
                                success_states.insert(task_id.clone());
                                failed_states.remove(task_id);
                            }
                            _ => {}
                        }
                        unfinished_ids.remove(id);
                        changed = true;
                    }
                }
                if unfinished_ids.is_empty() {
                    finished = true;
                }
            } else {
                let mut propagated = HashSet::new();
                for (id, task_id) in propagatable {
                    let parents = &graph.upstreams[&task_id];
                    let failed = parents.iter().any(|parent| {
                        matches!(
                            ti_states.get(parent).and_then(|state| state.as_deref()),
                            Some("failed" | "upstream_failed")
                        )
                    });
                    let skipped = parents.iter().any(|parent| {
                        ti_states.get(parent).and_then(|state| state.as_deref()) == Some("skipped")
                    });
                    let Some(state) = (if failed {
                        Some("upstream_failed")
                    } else if skipped {
                        Some("skipped")
                    } else {
                        None
                    }) else {
                        continue;
                    };
                    let updated = match transaction.execute(
                        "UPDATE task_instance AS t
                         SET state = ?1, start_date = coalesce(t.start_date, ?2),
                             end_date = coalesce(t.end_date, ?2),
                             duration = (julianday(coalesce(t.end_date, ?2))
                                 - julianday(coalesce(t.start_date, ?2))) * 86400.0,
                             retry_reason = NULL, retry_delay_override = NULL,
                             retry_at = NULL, updated_at = ?2
                          WHERE t.id = ?3 AND t.working_set IS TRUE
                              AND (t.state IS NULL OR t.state = 'up_for_retry')
                              AND EXISTS (
                                 SELECT 1 FROM dag_run AS r
                                 WHERE r.id = ?4 AND r.state = 'running'
                                     AND r.dag_id = t.dag_id AND r.run_id = t.run_id
                             )",
                        params![state, now, id, run_id],
                    ) {
                        Ok(updated) => updated,
                        Err(error) if is_busy(&error) => return Ok(None),
                        Err(error) => return Err(sql_error(error)),
                    };
                    if updated != 1 {
                        return Ok(None);
                    }
                    propagated.insert(id);
                }
            }
            let terminal = if finished {
                if graph.leaves.is_empty()
                    || graph.leaves.iter().any(|task_id| !seen.contains(task_id))
                {
                    delegate.push(run_id);
                    continue;
                }
                if graph
                    .leaves
                    .iter()
                    .any(|task_id| failed_states.contains(task_id))
                {
                    Some("failed")
                } else if graph
                    .leaves
                    .iter()
                    .all(|task_id| success_states.contains(task_id))
                {
                    Some("success")
                } else {
                    delegate.push(run_id);
                    continue;
                }
            } else {
                None
            };
            if let Some(state) = terminal {
                let updated = match transaction.execute(
                    &format!(
                        "UPDATE dag_run AS r
                         SET state = ?1, end_date = ?2, updated_at = ?2,
                             last_scheduling_decision = ?2
                         WHERE r.id = ?3 AND r.state = 'running'
                             AND NOT EXISTS (
                                 SELECT 1 FROM task_instance AS t
                                 WHERE t.dag_id = r.dag_id AND t.run_id = r.run_id
                                     AND t.working_set IS TRUE
                                     AND (t.state IS NULL OR t.state IN ({UNFINISHED_TASK_STATES_SQL}))
                             )"
                    ),
                    params![state, now, run_id],
                ) {
                    Ok(updated) => updated,
                    Err(error) if is_busy(&error) => return Ok(None),
                    Err(error) => return Err(sql_error(error)),
                };
                if updated != 1 {
                    delegate.push(run_id);
                    continue;
                }
                let updated = match transaction.execute(
                    "UPDATE dag AS d
                     SET exceeds_max_non_backfill = CASE WHEN (
                             SELECT count(*) FROM dag_run AS r
                             WHERE r.dag_id = d.dag_id AND r.run_type != 'backfill'
                                 AND r.state IN ('queued', 'running')
                         ) >= coalesce(d.max_active_runs, 0) THEN 1 ELSE 0 END
                     WHERE d.dag_id = ?1",
                    params![dag_id],
                ) {
                    Ok(updated) => updated,
                    Err(error) if is_busy(&error) => return Ok(None),
                    Err(error) => return Err(sql_error(error)),
                };
                if updated != 1 {
                    return Ok(None);
                }
                continue;
            }
            let ready: Vec<String> = ready
                .into_iter()
                .filter(|(_id, task_id)| {
                    !matches!(
                        ti_states.get(task_id).and_then(|state| state.as_deref()),
                        Some("upstream_failed" | "skipped")
                    ) && graph.upstreams.get(task_id).is_some_and(|parents| {
                        parents.iter().all(|parent| success.contains(parent))
                    })
                })
                .map(|(id, _)| id)
                .collect();

            let updated = match transaction.execute(
                "UPDATE dag_run SET last_scheduling_decision = ?1, scheduled_by_job_id = ?2
                 WHERE id = ?3 AND state = 'running'",
                params![now, job_id, run_id],
            ) {
                Ok(updated) => updated,
                Err(error) if is_busy(&error) => return Ok(None),
                Err(error) => return Err(sql_error(error)),
            };
            if updated != 1 {
                delegate.push(run_id);
                continue;
            }
            for id in ready {
                let updated = match transaction.execute(
                    "UPDATE task_instance AS t
                     SET state = 'scheduled', scheduled_dttm = ?1,
                         try_number = CASE WHEN t.try_number = 0 THEN 1 ELSE t.try_number END,
                         retry_reason = NULL, retry_delay_override = NULL, retry_at = NULL
                     WHERE t.id = ?2 AND t.working_set IS TRUE
                         AND (t.state IS NULL OR (t.state = 'up_for_retry'
                             AND t.retry_at IS NOT NULL AND t.retry_at <= ?1))
                         AND EXISTS (
                             SELECT 1 FROM dag_run AS r
                             WHERE r.id = ?3 AND r.state = 'running'
                                 AND r.dag_id = t.dag_id AND r.run_id = t.run_id
                         )",
                    params![now, id, run_id],
                ) {
                    Ok(updated) => updated,
                    Err(error) if is_busy(&error) => return Ok(None),
                    Err(error) => return Err(sql_error(error)),
                };
                if updated != 1 {
                    return Ok(None);
                }
            }
        }
        transaction.commit().map_err(sql_error)?;
        Ok(Some(delegate))
    }

    fn claim_task(
        &mut self,
        inputs: &Inputs<'_>,
        max_tis: i64,
        job_id: i64,
        now: &str,
        lease: File,
    ) -> PyResult<(String, usize)> {
        if max_tis <= 0 {
            return Ok(("committed".into(), 0));
        }

        let transaction = match self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
        {
            Ok(transaction) => transaction,
            Err(error) if is_busy(&error) => return Ok(("locked".into(), 0)),
            Err(error) => return Err(sql_error(error)),
        };

        let (limit, mut starved_pools, pools, mut starved_tasks) =
            match pool_capacity(&transaction, max_tis)? {
                Some(capacity) => capacity,
                None => return Ok(("committed".into(), 0)),
            };
        let selected = loop {
            let sql = format!(
                "WITH active AS (
                    SELECT dag_id, run_id, count(*) AS occupied
                    FROM task_instance
                    WHERE working_set IS TRUE AND state IN ('queued', 'running')
                    GROUP BY dag_id, run_id
                ), ranked AS (
                    SELECT {TASK_COLUMNS}, t.pool AS selected_pool,
                        d.max_active_tasks AS max_active_tasks,
                        coalesce({NATIVE_TASK_REQUIREMENTS}, 0) AS supported,
                        row_number() OVER (
                            PARTITION BY t.dag_id, t.run_id
                            ORDER BY -t.priority_weight, r.logical_date, t.region_index
                        ) AS rank
                    FROM task_instance AS t
                    JOIN dag_run AS r ON r.dag_id = t.dag_id AND r.run_id = t.run_id
                    JOIN dag AS d ON d.dag_id = t.dag_id
                    LEFT JOIN dag_version AS dv ON dv.id = r.created_dag_version_id
                    LEFT JOIN active AS a ON a.dag_id = t.dag_id AND a.run_id = t.run_id
                    WHERE t.working_set IS TRUE AND t.state = 'scheduled'
                        AND r.state = 'running' AND NOT d.is_paused AND d.bundle_name IS NOT NULL
                        AND coalesce(a.occupied, 0) < d.max_active_tasks
                        AND t.pool NOT IN (SELECT value FROM json_each(:starved_pools))
                        AND (t.dag_id, t.task_id) NOT IN (
                            SELECT value ->> 0, value ->> 1 FROM json_each(:starved_tasks)
                        )
                )
                SELECT * FROM ranked WHERE rank <= max_active_tasks
                ORDER BY -priority_weight, logical_date, region_index LIMIT :limit"
            );
            let mut statement = transaction.prepare(&sql).map_err(sql_error)?;
            let rows = statement
                .query_map(
                    named_params! {
                        ":starved_pools": json!(starved_pools).to_string(),
                        ":starved_tasks": json!(starved_tasks).to_string(),
                        ":limit": limit,
                        ":sentinel_region": SENTINEL_REGION,
                    },
                    |row| {
                        let supported = row.get::<_, i64>("supported")? != 0;
                        let pool: String = row.get::<_, String>("selected_pool")?;
                        let slots: i64 = row.get::<_, i64>("pool_slots")?;
                        let dto = Task::read(row)?;
                        Ok((supported, pool, slots, dto))
                    },
                )
                .map_err(sql_error)?;

            let mut found = None;
            let mut count = 0;
            for row in rows {
                let (supported, pool, slots, dto) = row.map_err(sql_error)?;
                count += 1;
                if !supported {
                    return Ok(("fallback".into(), 0));
                }
                if found.is_some() {
                    continue;
                }
                match pools.get(&pool) {
                    None => starved_pools.push(pool),
                    Some(&(total, open)) if (total != -1 && slots > total) || slots > open => {
                        starved_tasks.push((dto.dag_id, dto.task_id));
                    }
                    Some(_) => found = Some(dto),
                }
            }
            if found.is_some() || count < limit {
                break found;
            }
        };

        let Some(dto) = selected else {
            transaction.commit().map_err(sql_error)?;
            return Ok(("committed".into(), 0));
        };

        let Some(workload) = prepare_workload(inputs, &transaction, &dto)? else {
            return Ok(("fallback".into(), 0));
        };
        let updated = match transaction.execute(
            "UPDATE task_instance SET state = 'queued', queued_dttm = ?1,
                queued_by_job_id = ?2, updated_at = ?3
            WHERE id = ?4 AND working_set IS TRUE AND state = 'scheduled'",
            params![now, job_id, now, workload.id],
        ) {
            Ok(updated) => updated,
            Err(error) if is_busy(&error) => return Ok(("locked".into(), 0)),
            Err(error) => return Err(sql_error(error)),
        };
        if updated != 1 {
            transaction.commit().map_err(sql_error)?;
            return Ok(("committed".into(), 0));
        }
        workload
            .reserve(&transaction, job_id, None)
            .map_err(sql_error)?;
        transaction.commit().map_err(sql_error)?;
        Ok((
            "committed".into(),
            usize::from(self.launch(workload, lease)?),
        ))
    }
}

impl Run {
    fn pinned(&self) -> bool {
        self.bundle_version
            .as_deref()
            .is_some_and(|v| !v.is_empty())
    }

    fn claimable(&self) -> bool {
        self.backfill_id.is_none()
            && (self.run_type == "manual"
                || (self.run_type == "scheduled"
                    && self.triggered_by.as_deref() == Some("TIMETABLE")
                    && (self.pinned() || self.timetable.periodic())))
    }
}

struct DependencyTi {
    id: String,
    task_id: String,
    state: Option<String>,
    retry_at: Option<String>,
    dag_version_id: Option<String>,
    region_index: i64,
    region_id: Option<String>,
}

#[derive(Clone)]
pub(crate) struct DependencyGraph {
    upstreams: HashMap<String, Vec<String>>,
    leaves: HashSet<String>,
    mapped: HashSet<String>,
    callbacks: bool,
}

pub(crate) struct LoadedDag {
    dag: Value,
    schedule: crate::dag_schedule::Schedule,
    graph: DependencyGraph,
    downstreams: HashMap<String, Vec<String>>,
    tasks: HashMap<String, Operator>,
}

#[derive(serde::Deserialize)]
struct Operator {
    task_type: String,
    _operator_name: Option<String>,
    _task_display_name: Option<String>,
    queue: Option<String>,
    pool: Option<String>,
    pool_slots: Option<i64>,
    retries: Option<i64>,
    priority_weight: Option<i64>,
    weight_rule: Option<String>,
    start_date: Option<f64>,
    end_date: Option<f64>,
    #[serde(default)]
    _is_mapped: bool,
    #[serde(default)]
    is_stub: bool,
    #[serde(default)]
    inlets: Vec<Value>,
    #[serde(default)]
    outlets: Vec<Value>,
}

fn inactive(obj: &Value, fields: &[&str]) -> bool {
    fields.iter().all(|key| {
        let v = &obj[*key];
        v.is_null() || v == false || v.as_array().is_some_and(Vec::is_empty)
    })
}

fn invalid() -> PyErr {
    PyValueError::new_err("invalid or unsupported serialized DAG for native scheduling")
}

fn date(value: &str) -> PyResult<chrono::DateTime<chrono::Utc>> {
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f")
        .map(|d| d.and_utc())
        .map_err(executor::error)
}

// Only decode fields written with the v3 value codec. Template fields are
// ordinary JSON, including user dictionaries with __type or __class keys.
fn validate_value(value: &Value) -> PyResult<()> {
    match value {
        Value::Array(items) => items.iter().try_for_each(validate_value),
        Value::Object(fields) => {
            let inner = fields.get("__var").ok_or_else(invalid)?;
            match value["__type"].as_str() {
                Some("dict") => inner
                    .as_object()
                    .ok_or_else(invalid)?
                    .values()
                    .try_for_each(validate_value),
                Some("tuple" | "set") => inner
                    .as_array()
                    .ok_or_else(invalid)?
                    .iter()
                    .try_for_each(validate_value),
                Some("timedelta" | "datetime") if inner.is_number() => Ok(()),
                Some("timezone") if inner.is_string() || inner.is_number() => Ok(()),
                Some("base_exc_ser" | "airflow_exc_ser") => validate_value(inner),
                Some("param" | "k8s.V1Pod" | "relativedelta" | "deadline_alert")
                    if inner.is_object() =>
                {
                    Ok(())
                }
                Some("arg_not_set") if inner.is_null() => Ok(()),
                Some("asset") if inner["name"].is_string() && inner["uri"].is_string() => Ok(()),
                Some("asset_alias") if inner["name"].is_string() && inner["group"].is_string() => {
                    Ok(())
                }
                Some("asset_all" | "asset_any") if inner["objects"].is_array() => Ok(()),
                Some("asset_ref") if inner["name"].is_string() ^ inner["uri"].is_string() => Ok(()),
                Some("mapped_argument") if inner["key"].is_string() => {
                    validate_value(&inner["input"]["value"])
                }
                Some("xcomref") if crate::dag_store::xcom_sources(inner).is_some() => Ok(()),
                _ => Err(invalid()),
            }
        }
        _ => Ok(()),
    }
}

fn validate_params(owner: &Value) -> PyResult<()> {
    let Some(params) = owner.get("params") else {
        return Ok(());
    };
    for entry in params.as_array().ok_or_else(invalid)? {
        let [key, param] = entry.as_array().ok_or_else(invalid)?.as_slice() else {
            return Err(invalid());
        };
        if !key.is_string() || param["__class"] != "airflow.sdk.definitions.param.Param" {
            return Err(invalid());
        }
        for field in ["default", "schema", "description", "source"] {
            validate_value(&param[field])?;
        }
    }
    Ok(())
}

impl LoadedDag {
    pub(crate) fn restore(raw: &[u8]) -> PyResult<Self> {
        let mut payload: Value = serde_json::from_slice(raw).map_err(executor::error)?;
        if let Some(text) = payload.as_str() {
            payload = serde_json::from_str(text).map_err(executor::error)?;
        }
        if payload["__version"] != 3 {
            return Err(invalid());
        }
        let dag = payload.get_mut("dag").ok_or_else(invalid)?.take();
        validate_params(&dag)?;
        // SDK task fields already include resolved DAG defaults.
        if let Some(defaults) = dag.get("default_args") {
            validate_value(defaults)?;
        }
        let schedule = crate::dag_schedule::Schedule::read(&dag)?;
        let kind = dag["timetable"]["__type"].as_str().ok_or_else(invalid)?;
        if !matches!(
            kind.rsplit_once('.').map(|p| p.0),
            Some(
                "airflow.timetables.interval"
                    | "airflow.timetables.trigger"
                    | "airflow.timetables.simple"
                    | "airflow.timetables.assets"
                    | "airflow.timetables.events"
            )
        ) || dag["max_consecutive_failed_dag_runs"] != 0
            || !inactive(
                &dag,
                &[
                    "partial",
                    "deadline",
                    "dagrun_timeout",
                    "has_task_concurrency_limits",
                    "fail_fast",
                    "has_dynamic_nodes",
                ],
            )
        {
            return Err(invalid());
        }
        let crate::dag_store::Definition {
            tasks: wrappers,
            mapped_members,
            loop_members,
            upstreams,
            leaves,
        } = crate::dag_store::definition(&dag).ok_or_else(invalid)?;
        let mut downstreams: HashMap<String, Vec<String>> = HashMap::new();
        for (child, parents) in &upstreams {
            for parent in parents {
                downstreams
                    .entry(parent.clone())
                    .or_default()
                    .push(child.clone());
            }
        }
        let mut tasks = HashMap::new();
        // Reuse the dispatch guard until iteration and expansion belong to the runtime.
        let mut mapped = loop_members;
        mapped.extend(mapped_members.iter().cloned());
        let mut callbacks = !inactive(
            &dag,
            &["has_on_failure_callback", "has_on_success_callback"],
        );
        for wrapper in wrappers {
            let mut value = wrapper["__var"].clone();
            validate_params(&value)?;
            let id = value["task_id"].as_str().ok_or_else(invalid)?.to_owned();
            if value["_is_mapped"] == true {
                let attr = match value["_expand_input_attr"].as_str() {
                    Some(attr @ ("expand_input" | "op_kwargs_expand_input")) => attr,
                    _ => return Err(invalid()),
                };
                if value["_needs_expansion"] == false {
                    return Err(invalid());
                }
                validate_value(&value[attr]["value"])?;
                let partial = value["partial_kwargs"].take();
                for (key, v) in partial.as_object().ok_or_else(invalid)? {
                    validate_value(v)?;
                    value
                        .as_object_mut()
                        .ok_or_else(invalid)?
                        .entry(key)
                        .or_insert_with(|| v.clone());
                }
                mapped.insert(id.clone());
            } else if value["_needs_expansion"] != mapped_members.contains(&id)
                || !value["expand_input"].is_null()
                || !value["op_kwargs_expand_input"].is_null()
                || !value["partial_kwargs"].is_null()
            {
                return Err(invalid());
            }
            callbacks |= !inactive(
                &value,
                &[
                    "has_on_execute_callback",
                    "has_on_failure_callback",
                    "has_on_retry_callback",
                    "has_on_skipped_callback",
                    "has_on_success_callback",
                ],
            );
            if value
                .get("trigger_rule")
                .is_some_and(|rule| rule != "all_success")
                || !inactive(
                    &value,
                    &[
                        "depends_on_past",
                        "wait_for_downstream",
                        "wait_for_past_depends_before_skipping",
                        "inherits_from_skipmixin",
                        "_can_skip_downstream",
                        "_is_empty",
                        "is_setup",
                        "is_teardown",
                        "executor",
                        "executor_config",
                        "start_from_trigger",
                        "start_trigger_args",
                        "on_failure_fail_dagrun",
                        "max_active_tis_per_dag",
                        "max_active_tis_per_dagrun",
                        "deps",
                        "run_as_user",
                    ],
                )
            {
                return Err(invalid());
            }
            for key in ["start_date", "end_date"] {
                if !value.as_object().ok_or_else(invalid)?.contains_key(key) && !dag[key].is_null()
                {
                    value[key] = dag[key].clone();
                }
            }
            let task: Operator = serde_json::from_value(value).map_err(executor::error)?;
            for asset in task.inlets.iter().chain(&task.outlets) {
                validate_value(asset)?;
            }
            tasks.insert(id, task);
        }
        if tasks.is_empty() {
            return Err(invalid());
        }
        Ok(Self {
            dag,
            schedule,
            tasks,
            downstreams,
            graph: DependencyGraph {
                upstreams,
                leaves,
                mapped,
                callbacks,
            },
        })
    }

    fn matches(&self, id: &str, timetable: &Timetable) -> bool {
        self.dag["dag_id"] == id && timetable.timetable_type.as_deref() == Some(&self.schedule.name)
    }

    fn weight(&self, id: &str) -> PyResult<i64> {
        let mut pending = vec![id];
        let mut seen = HashSet::new();
        let mut weight = 0i64;
        let rule = self.tasks[id]
            .weight_rule
            .as_deref()
            .unwrap_or("downstream");
        while let Some(next) = pending.pop() {
            if !seen.insert(next) {
                continue;
            }
            weight = weight
                .checked_add(self.tasks[next].priority_weight.unwrap_or(1))
                .ok_or_else(invalid)?;
            match rule {
                "absolute" => break,
                "upstream" => pending.extend(self.graph.upstreams[next].iter().map(String::as_str)),
                "downstream" => pending.extend(
                    self.downstreams
                        .get(next)
                        .into_iter()
                        .flatten()
                        .map(String::as_str),
                ),
                _ => return Err(invalid()),
            }
        }
        Ok(weight.clamp(i32::MIN.into(), i32::MAX.into()))
    }
}

impl Operator {
    fn in_range(&self, logical: chrono::DateTime<chrono::Utc>) -> bool {
        let ts = logical.timestamp_micros();
        self.start_date
            .is_none_or(|d| ts >= (d * 1e6).round() as i64)
            && self.end_date.is_none_or(|d| ts <= (d * 1e6).round() as i64)
    }
}

struct PreparedRun {
    dates: Dates,
    run: Option<String>,
    dag: std::rc::Rc<LoadedDag>,
    bundle_version: Option<String>,
}

fn carrier_json(trace: &str) -> String {
    let span = uuid::Uuid::now_v7().simple().to_string();
    json!({"__var":{"traceparent":format!("00-{trace}-{}-00",&span[16..])},"__type":"dict"})
        .to_string()
}

fn prepare_scheduled_run(
    inputs: &Inputs<'_>,
    db: &Connection,
    candidate: &Schedule,
    now: &str,
) -> PyResult<Option<PreparedRun>> {
    let Some(version) = candidate.dag_version_id.as_deref() else {
        return Ok(None);
    };
    if !candidate.timetable.periodic() || candidate.has_task_concurrency_limits {
        return Ok(None);
    }
    if let Some(types) = candidate
        .allowed_run_types
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        let allowed: Value = serde_json::from_str(types).map_err(executor::error)?;
        if !allowed.is_null()
            && !allowed
                .as_array()
                .is_some_and(|types| types.iter().any(|v| v == "scheduled"))
        {
            return Ok(None);
        }
    }
    let Some(dag) = inputs.load_dag(db, version)? else {
        return Ok(None);
    };
    if !dag.matches(&candidate.dag_id, &candidate.timetable) {
        return Err(invalid());
    }
    let d = &candidate.dates;
    let run_after = date(d.next_dagrun_create_after.as_deref().ok_or_else(invalid)?)?;
    let start = d
        .next_dagrun_data_interval_start
        .clone()
        .ok_or_else(invalid)?;
    let end = d
        .next_dagrun_data_interval_end
        .clone()
        .ok_or_else(invalid)?;
    let sql = format!(
        "SELECT {RUN_COLUMNS} FROM dag_run AS r
         JOIN dag AS d ON d.dag_id = r.dag_id
         WHERE r.dag_id = ?1 AND r.logical_date = ?2 LIMIT 1"
    );
    let existing = db
        .query_row(
            &sql,
            params![candidate.dag_id, candidate.dates.next_dagrun],
            Run::read,
        )
        .optional()
        .map_err(sql_error)?;
    let bundle_version = if dag.dag["disable_bundle_versioning"] == true {
        None
    } else {
        candidate.bundle_version.clone()
    };
    let previous = match &existing {
        Some(run) => run
            .data_interval_start
            .clone()
            .zip(run.data_interval_end.clone())
            .ok_or_else(invalid)?,
        None => (start, end),
    };
    let (start, end) = dag.schedule.next(&dag.dag, now, Some(previous))?.unzip();
    let dates = Dates {
        next_dagrun: start.clone(),
        next_dagrun_data_interval_start: start,
        next_dagrun_data_interval_end: end.clone(),
        next_dagrun_create_after: end,
    };
    let run = if existing.is_none() {
        Some(format!(
            "scheduled__{}",
            run_after.to_rfc3339_opts(
                if run_after.timestamp_subsec_micros() == 0 {
                    chrono::SecondsFormat::Secs
                } else {
                    chrono::SecondsFormat::Micros
                },
                false
            )
        ))
    } else {
        None
    };
    Ok(Some(PreparedRun {
        dates,
        run,
        dag,
        bundle_version,
    }))
}

fn dependency_graph(
    inputs: &Inputs<'_>,
    db: &Connection,
    run: &Run,
) -> PyResult<Option<DependencyGraph>> {
    let Some(version) = run.created_dag_version_id.as_deref() else {
        return Ok(None);
    };
    if !run.claimable()
        || !(run.pinned()
            || run.timetable.periodic()
            || (run.timetable.plain()
                && run.timetable.timetable_type.as_deref() == Some("NullTimetable")))
    {
        return Ok(None);
    }
    if !run.pinned() {
        let latest: Option<String> = db
            .query_row(
                "SELECT id FROM dag_version WHERE dag_id=?1 ORDER BY version_number DESC LIMIT 1",
                [&run.dag_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(sql_error)?;
        if latest.as_deref() != Some(version) {
            return Ok(None);
        }
    }
    let Some(dag) = inputs.load_dag(db, version)? else {
        return Ok(None);
    };
    // A versioned run can outlive the timetable in the current dag row.
    if dag.dag["dag_id"] != run.dag_id
        || !(dag.schedule.periodic()
            || (run.run_type == "manual" && dag.schedule.name == "NullTimetable"))
    {
        return Err(invalid());
    }
    if let Some(logical) = run.logical_date.as_deref() {
        let logical = date(logical)?;
        if logical > chrono::Utc::now() || dag.tasks.values().any(|task| !task.in_range(logical)) {
            return Ok(None);
        }
    }
    Ok(Some(dag.graph.clone()))
}

fn dependency_tis(
    transaction: &rusqlite::Transaction<'_>,
    dag_id: &str,
    run_id: &str,
) -> PyResult<Vec<DependencyTi>> {
    let sql = "SELECT t.id AS id, t.task_id AS task_id, t.state AS state,
            t.retry_at AS retry_at,
            t.dag_version_id AS dag_version_id, t.region_index AS region_index,
            t.region_id AS region_id
        FROM task_instance AS t
        WHERE t.dag_id = ?1 AND t.run_id = ?2 AND t.working_set IS TRUE
        ORDER BY t.task_id";
    let mut statement = transaction.prepare(sql).map_err(sql_error)?;
    let rows = statement
        .query_map(params![dag_id, run_id], |row| {
            Ok(DependencyTi {
                id: row.get("id")?,
                task_id: row.get("task_id")?,
                state: row.get("state")?,
                retry_at: row.get("retry_at")?,
                dag_version_id: row.get("dag_version_id")?,
                region_index: row.get("region_index")?,
                region_id: row.get("region_id")?,
            })
        })
        .map_err(sql_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sql_error)
}

fn prepare_workload(
    inputs: &Inputs<'_>,
    db: &Connection,
    task: &Task,
) -> PyResult<Option<Workload>> {
    let (Some(version), Some(path)) = (
        task.dag_version_id.as_deref(),
        task.relative_fileloc.as_deref().filter(|v| !v.is_empty()),
    ) else {
        return Ok(None);
    };
    let Some(dag) = inputs.load_dag(db, version)? else {
        return Ok(None);
    };
    if dag.dag["dag_id"] != task.dag_id
        || dag.graph.callbacks
        || dag.graph.mapped.contains(&task.task_id)
        // Asset event handling is required only when dispatching the owning task.
        || !dag.tasks.get(&task.task_id).is_some_and(|op| {
            op.inlets.is_empty() && op.outlets.is_empty()
        })
    {
        return Ok(None);
    }
    let data = if task
        .bundle_version
        .as_deref()
        .is_some_and(|s| !s.is_empty())
        && task.bundle_version == task.version_bundle_version
    {
        task.version_data.as_deref()
    } else {
        None
    };
    let (python, payload) = inputs.workload(task, version, path, data)?;
    Ok(Some(Workload {
        id: task.id.clone(),
        generation: uuid::Uuid::now_v7().simple().to_string(),
        python,
        payload,
    }))
}

fn pool_capacity(
    transaction: &rusqlite::Transaction<'_>,
    max_tis: i64,
) -> PyResult<
    Option<(
        i64,
        Vec<String>,
        HashMap<String, (i64, i64)>,
        Vec<(String, String)>,
    )>,
> {
    let mut statement = transaction
        .prepare(
            "SELECT p.pool, p.slots, coalesce(sum(t.pool_slots), 0)
            FROM slot_pool AS p
            LEFT JOIN task_instance AS t ON t.pool = p.pool AND t.working_set IS TRUE
                AND (t.state IN ('queued', 'running')
                    OR (p.include_deferred AND t.state = 'deferred'))
            GROUP BY p.pool, p.slots",
        )
        .map_err(sql_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(sql_error)?;

    let mut pools = HashMap::new();
    let mut starved_pools = Vec::new();
    let mut free = 0_i64;
    for row in rows {
        let (name, total, used) = row.map_err(sql_error)?;
        let open = if total == -1 {
            i64::MAX
        } else {
            total.saturating_sub(used)
        };
        if open <= 0 {
            starved_pools.push(name.clone());
        }
        free = free.saturating_add(open.max(0));
        pools.insert(name, (total, open));
    }
    let limit = max_tis.min(free);
    Ok((limit > 0).then_some((limit, starved_pools, pools, Vec::new())))
}

pub(crate) fn run(py: Python<'_>) -> PyResult<()> {
    crate::compat::scheduler::with_inputs(py, |inputs| {
        let mut scheduler =
            NativeScheduler::new(inputs.database.canonicalize().map_err(executor::error)?)?;
        let job_id = scheduler
            .connection
            .query_row(
                "INSERT INTO job(job_type, state, start_date, latest_heartbeat, executor_class)
             VALUES ('SchedulerJob', 'running', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP, 'Executor')
             RETURNING id",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map_err(sql_error)?;
        let result = scheduler.drive(&inputs, job_id);
        let drained = py.detach(|| scheduler.wait_for_task());
        let state = if result.is_ok() && drained.is_ok() {
            "success"
        } else {
            "failed"
        };
        scheduler.connection.execute(
            "UPDATE job SET state = ?1, end_date = CURRENT_TIMESTAMP WHERE id = ?2 AND state = 'running'",
            params![state, job_id],
        ).map_err(sql_error)?;
        result.and(drained)
    })
}

impl NativeScheduler {
    fn drive(
        &mut self,
        inputs: &crate::compat::scheduler::Inputs<'_>,
        job_id: i64,
    ) -> PyResult<()> {
        while !inputs.stopping()? {
            let (now, stale): (String, String) = self
                .connection
                .query_row(
                    "UPDATE job SET latest_heartbeat = strftime('%Y-%m-%d %H:%M:%f000','now')
                 WHERE id = ?1 AND state = 'running'
                 RETURNING latest_heartbeat, datetime('now', '-' || ?2 || ' seconds')",
                    params![job_id, inputs.health_threshold],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(sql_error)?;
            self.recover_queued_workloads(inputs, job_id, 1, &stale)?
                .ok_or_else(|| PyValueError::new_err("unsupported queued workload"))?;
            self.run_iteration(inputs, job_id, &now)?;
            inputs
                .python()
                .detach(|| std::thread::sleep(Duration::from_secs(1)));
        }
        Ok(())
    }
}
