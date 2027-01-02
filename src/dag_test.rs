//! Scheduling a fresh, isolated DAG.test run on Airflow's SQLite metadata.
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};

pub(crate) enum Error {
    Sql(rusqlite::Error),
    Invalid(&'static str),
    Unsupported(String),
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sql(error)
    }
}

pub(crate) trait Runtime {
    type Failure: From<Error>;
    fn expand_input(&self, task: &str) -> Result<Input, Self::Failure>;
    fn retry_settings(&self, task: &str) -> Result<(f64, f64), Self::Failure>;
    fn backoff(&self, task: &str, logical: Option<String>) -> Result<Backoff, Self::Failure>;
    fn matches(&self, task: &str) -> Result<bool, Self::Failure>;
    fn dispatch(&self, payload: String, path: String, bundle: String) -> Result<(), Self::Failure>;
    fn heartbeat(&self) -> Result<Vec<String>, Self::Failure>;
    fn wait_for_worker(&self) -> Result<(), Self::Failure>;
    fn wait_for_retry(&self, seconds: f64) -> Result<(), Self::Failure>;
}

pub(crate) fn worker_finished(state: &str) -> bool {
    matches!(state, "success" | "failed")
}

pub(crate) struct Backoff {
    pub dag_id: String,
    pub date: String,
    pub cap: f64,
    pub maximum: Option<f64>,
}

pub(crate) fn product_indices(mut index: usize, mut lengths: Vec<usize>) -> Option<Vec<usize>> {
    for dimension in lengths.iter_mut().rev() {
        let offset = index.checked_rem(*dimension)?;
        index /= *dimension;
        *dimension = offset;
    }
    (index == 0).then_some(lengths)
}

pub(crate) enum Input {
    Literal(usize),
    XCom { id: String, key: String },
    Product(Vec<Input>),
    Concat(Vec<Input>),
    Zip { inputs: Vec<Input>, shortest: bool },
}

pub(crate) struct Task {
    pub parents: HashSet<String>,
    pub rule: String,
    pub setup: bool,
    pub teardown_fail_run: Option<bool>,
    pub mapped: bool,
    pub group: Option<String>,
}

struct Slot {
    id: String,
    task: String,
    index: i64,
    state: Option<String>,
    decision: Value,
}

impl Task {
    fn counts_for_run(&self) -> bool {
        self.teardown_fail_run.unwrap_or(true)
    }
}

impl Slot {
    fn excludes(&self, child: &str) -> bool {
        let contains = |values: &Vec<Value>| values.iter().any(|v| v == child);
        self.decision["skipped"].as_array().is_some_and(contains)
            || self.decision["followed"]
                .as_array()
                .is_some_and(|values| !contains(values))
    }

    fn next(
        &self,
        graph: &HashMap<String, Task>,
        slots: &[Slot],
    ) -> Result<Option<&'static str>, Error> {
        let task = &graph[&self.task];
        if task.parents.is_empty() {
            return Ok(Some("queued"));
        }
        let mut waiting = false;
        let (mut successes, mut failures, mut skipped, mut direct_failed) = (0, 0, 0, 0);
        let (mut setups, mut setup_successes) = (0, 0);
        for parent in &task.parents {
            // Siblings in a mapped group share an index, not a physical region ID.
            let source = graph
                .get(parent)
                .ok_or(Error::Invalid("unknown upstream task"))?;
            let paired = task.group.is_some() && task.group == source.group;
            let mut found = false;
            for upstream in slots.iter().filter(|s| {
                s.task == *parent && (!paired || self.index < 0 || s.index == self.index)
            }) {
                found = true;
                if source.setup {
                    setups += 1;
                }
                match upstream.state.as_deref() {
                    Some("failed") => {
                        failures += 1;
                        direct_failed += 1;
                    }
                    Some("upstream_failed") => failures += 1,
                    Some("skipped") => skipped += 1,
                    Some("success") => {
                        if upstream.excludes(&self.task) {
                            return Ok(Some("skipped"));
                        }
                        successes += 1;
                        if source.setup {
                            setup_successes += 1;
                        }
                    }
                    _ => waiting = true,
                }
            }
            if !found {
                return Err(Error::Invalid("unresolved mapped dependency"));
            }
        }
        let rule = task.rule.as_str();
        let failed = "upstream_failed";
        let skip = "skipped";
        let ready = "queued";
        Ok(Some(match rule {
            "always" => ready,
            "one_success" if successes > 0 => ready,
            "one_failed" if failures > 0 => ready,
            "one_done" if successes + direct_failed > 0 => ready,
            _ if waiting => return Ok(None),
            "one_success" if failures > 0 => failed,
            "one_success" | "one_failed" | "one_done" => skip,
            "all_success" | "none_failed" | "none_failed_min_one_success" if failures > 0 => failed,
            "all_success" | "none_skipped" if skipped > 0 => skip,
            "none_failed_min_one_success" if successes == 0 => skip,
            "all_failed" if successes + skipped > 0 => skip,
            "all_skipped" if successes + failures > 0 => skip,
            "all_done_min_one_success" if successes == 0 => {
                if failures > 0 {
                    failed
                } else {
                    skip
                }
            }
            "all_done_setup_success" if setups > 0 && setup_successes == 0 => {
                if failures > 0 {
                    failed
                } else {
                    skip
                }
            }
            "all_done"
            | "all_success"
            | "all_failed"
            | "all_skipped"
            | "none_failed"
            | "none_skipped"
            | "all_done_min_one_success"
            | "all_done_setup_success"
            | "none_failed_min_one_success" => ready,
            _ => {
                return Err(Error::Unsupported(format!("unknown trigger rule {rule}")));
            }
        }))
    }
}

fn read_slots(db: &Connection, run: i64) -> rusqlite::Result<Vec<Slot>> {
    db.prepare(
        "SELECT t.id,t.task_id,t.region_index,t.state,x.value
         FROM dag_run r JOIN task_instance t USING(dag_id,run_id)
         LEFT JOIN xcom_v2 x ON x.task_instance_id=t.id AND x.key='skipmixin_key'
         WHERE r.id=? AND r.state='running' AND r.triggered_by='TEST' AND t.working_set IS TRUE",
    )?
    .query_map([run], |row| {
        let decision = row
            .get::<_, Option<String>>(4)?
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    4,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?
            .unwrap_or(Value::Null);
        Ok(Slot {
            id: row.get(0)?,
            task: row.get(1)?,
            index: row.get(2)?,
            state: row.get(3)?,
            decision,
        })
    })?
    .collect()
}

// Consult committed XCom metadata without loading the producer's return value.
impl Input {
    fn length(&self, db: &Connection, run: i64) -> Result<usize, Error> {
        let length = |v: &Input| v.length(db, run);
        match self {
            Self::Literal(n) => Ok(*n),
            Self::XCom { id, key } => Ok(db.query_row(
                "SELECT CASE WHEN max(t.region_index)>=0 THEN count(x.id)
 ELSE coalesce(max(x.mapped_length),max(json_array_length(x.value)),0) END
 FROM dag_run r JOIN task_instance t USING(dag_id,run_id)
 LEFT JOIN xcom_v2 x ON x.task_instance_id=t.id AND x.key=?
 WHERE r.id=? AND t.task_id=? AND t.working_set IS TRUE AND t.state='success'",
                params![key, run, id],
                |r| r.get(0),
            )?),
            Self::Product(inputs) => inputs.iter().try_fold(1usize, |n, v| {
                n.checked_mul(length(v)?)
                    .ok_or(Error::Invalid("mapped length overflow"))
            }),
            Self::Concat(inputs) => inputs.iter().try_fold(0usize, |n, v| {
                n.checked_add(length(v)?)
                    .ok_or(Error::Invalid("mapped length overflow"))
            }),
            Self::Zip { inputs, shortest } => {
                let lengths = inputs.iter().map(length).collect::<Result<Vec<_>, _>>()?;
                Ok(if *shortest {
                    lengths.into_iter().min()
                } else {
                    lengths.into_iter().max()
                }
                .unwrap_or(0))
            }
        }
    }
}

fn expand(db: &Connection, run: i64, input: Input, slot: &Slot) -> Result<(), Error> {
    let count = input.length(db, run)?;
    if count == 0 {
        db.execute("UPDATE task_instance SET state='skipped',start_date=CURRENT_TIMESTAMP,end_date=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP WHERE id=?", [&slot.id])?;
        return Ok(());
    }
    db.execute(
        "UPDATE task_instance SET region_index=0 WHERE id=?",
        [&slot.id],
    )?;
    for index in 1..count {
        copy_instance(db, &slot.id, index as i64, false)?;
    }
    Ok(())
}

fn copy_instance(db: &Connection, id: &str, index: i64, retry: bool) -> Result<(), Error> {
    db.execute(
        "INSERT INTO task_instance
 (id,region_index,task_id,dag_id,run_id,region_id,try_number,max_tries,working_set,
     hostname,unixname,pool,pool_slots,queue,priority_weight,operator,custom_operator_name,
     is_stub,executor,executor_config,updated_at,context_carrier,task_display_name,dag_version_id,state)
 SELECT ?1,?2,task_id,dag_id,run_id,region_id,try_number+?3,max_tries,1,
     hostname,unixname,pool,pool_slots,queue,priority_weight,operator,custom_operator_name,
     is_stub,executor,executor_config,CURRENT_TIMESTAMP,context_carrier,task_display_name,dag_version_id,
     CASE WHEN ?3 THEN 'up_for_retry' END
 FROM task_instance WHERE id=?4", params![uuid::Uuid::now_v7().simple().to_string(),index,retry,id])?;
    Ok(())
}

fn remaining_delay<R: Runtime>(
    db: &Connection,
    runtime: &R,
    slot: &Slot,
) -> Result<f64, R::Failure> {
    let (deadline, seconds, attempt, logical): (Option<f64>, Option<f64>, i64, Option<String>) = db
        .query_row(
            "SELECT unixepoch(t.retry_at,'subsec')-unixepoch('now','subsec'),
 t.retry_delay_override,t.try_number-1,r.logical_date
 FROM task_instance t JOIN dag_run r USING(dag_id,run_id) WHERE t.id=?",
            [&slot.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(Error::Sql)?;
    if let Some(remaining) = deadline {
        return Ok(remaining);
    }
    let delay = if let Some(seconds) = seconds {
        seconds
    } else {
        let (mut delay, factor) = runtime.retry_settings(&slot.task)?;
        if factor > 0. && factor != 1. {
            let Backoff {
                dag_id,
                date,
                cap,
                maximum,
            } = runtime.backoff(&slot.task, logical)?;
            let min = (delay * factor.powf((attempt - 1) as f64))
                .ceil()
                .clamp(1., cap) as u64;

            let seed = format!("{dag_id}#{}#{date}#{attempt}", slot.task);
            let digest = Sha1::digest(seed.as_bytes());
            let jitter = digest
                .iter()
                .fold(0u64, |acc, b| (acc * 256 + u64::from(*b)) % min);
            delay = cap.min((min + jitter) as f64);

            if let Some(max) = maximum {
                delay = delay.min(max);
            }
        }
        delay
    };
    db.execute(
        "UPDATE task_instance AS t SET retry_at=strftime('%Y-%m-%d %H:%M:%f',
 coalesce((SELECT prev.end_date FROM task_instance prev
 WHERE prev.dag_id=t.dag_id AND prev.run_id=t.run_id AND prev.task_id=t.task_id
 AND prev.region_id=t.region_id AND prev.region_index=t.region_index
 AND prev.try_number=t.try_number-1),'now'),? || ' seconds')
 WHERE id=? AND state='up_for_retry'",
        params![delay, slot.id],
    )
    .map_err(Error::Sql)?;
    Ok(db.query_row("SELECT unixepoch(retry_at,'subsec')-unixepoch('now','subsec') FROM task_instance WHERE id=?", [&slot.id],|r|r.get(0)).map_err(Error::Sql)?)
}

fn open_database(database: &str) -> Result<Connection, Error> {
    connect(database, OpenFlags::SQLITE_OPEN_READ_WRITE)
}

fn connect(database: &str, flags: OpenFlags) -> Result<Connection, Error> {
    let db = Connection::open_with_flags(database, flags)?;
    // Airflow retains pooled Python SQLite connections across DAG.test calls.
    // Let their SQLite runtime own the final WAL checkpoint and unlink.
    db.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )?;
    crate::dag_store::register_reader(&db)?;
    Ok(db)
}

pub(crate) fn sync_bundles(
    database: &str,
    defaults: &crate::sqlite::Defaults,
    mut bundles: Vec<crate::local_dags::BundleConfig>,
    target: Option<&str>,
) -> Result<Vec<crate::local_dags::BundleConfig>, Error> {
    let mut db = connect(
        database,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    defaults.initialize_empty(&tx)?;
    tx.execute("UPDATE dag_bundle SET active=0", [])?;
    tx.execute("DELETE FROM dag_bundle_team", [])?;
    for bundle in &bundles {
        tx.execute(
            "INSERT INTO dag_bundle(name, active, template_params) VALUES (?1, 1, '{}')
             ON CONFLICT(name) DO UPDATE SET active=1, signed_url_template=NULL, template_params='{}'",
            [&bundle.name],
        )?;
        if let Some(team) = &bundle.team_name {
            if tx.execute("INSERT INTO dag_bundle_team(dag_bundle_name,team_name) SELECT ?1,name FROM team WHERE name=?2",params![bundle.name,team])? == 0 {
                return Err(Error::Invalid("Unknown bundle team"));
            }
        }
    }
    tx.execute(
        "DELETE FROM import_error WHERE bundle_name IN (SELECT name FROM dag_bundle WHERE active=0)",
        [],
    )?;
    if let Some(target) = target {
        // On subsequent parses Airflow visits only the configured owner.
        let owner: Option<String> = tx.query_row(
            "SELECT (SELECT bundle_name FROM dag WHERE dag_id=?1)",
            [target],
            |row| row.get(0),
        )?;
        if bundles
            .iter()
            .any(|bundle| Some(&bundle.name) == owner.as_ref())
        {
            bundles.retain(|bundle| Some(&bundle.name) == owner.as_ref());
        }
    } else {
        // A fresh processor puts each newly discovered bundle's files at the queue front.
        bundles.reverse();
    }
    tx.commit()?;
    Ok(bundles)
}

pub(crate) fn purge_inactive_dag_warnings(database: &str) -> Result<(), Error> {
    open_database(database)?.execute(
        "DELETE FROM dag_warning WHERE dag_id IN (SELECT dag_id FROM dag WHERE is_stale=1)",
        [],
    )?;
    Ok(())
}

pub(crate) fn store_local_scan(
    database: &str,
    snapshots: &mut [crate::dag_store::Snapshot],
    scan: &crate::local_dags::BundleRefresh,
    threshold: Option<i32>,
    compress: bool,
    keys: &str,
    hash: impl Fn(String) -> Result<String, Error>,
) -> Result<(), Error> {
    let mut db = open_database(database)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(threshold) = threshold {
        // Only a full refresh can distinguish a deleted file from an unvisited one.
        let mut errors = tx.prepare("SELECT id,filename FROM import_error WHERE bundle_name=?")?;
        let mut removed = Vec::new();
        for row in errors.query_map([&scan.name], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
        })? {
            let (id, path) = row?;
            if path.is_none_or(|path| !scan.inventory.observed(path.as_ref())) {
                removed.push(id);
            }
        }
        for id in removed {
            tx.execute("DELETE FROM import_error WHERE id=?", [id])?;
        }
        let mut query = tx.prepare(
            "SELECT dag_id, relative_fileloc, last_parsed_time FROM dag
             WHERE bundle_name=? AND is_stale=0",
        )?;
        let mut rows = query.query([&scan.name])?;
        let mut stale = Vec::new();
        while let Some(row) = rows.next()? {
            let location: Option<String> = row.get(1)?;
            let parsed: Option<String> = row.get(2)?;
            if location.is_none_or(|path| {
                scan.inventory
                    .stale(path.as_ref(), parsed.as_deref(), threshold)
            }) {
                stale.push(row.get::<_, String>(0)?);
            }
        }
        let mut deactivate = tx.prepare("UPDATE dag SET is_stale=1 WHERE dag_id=?")?;
        for id in stale {
            deactivate.execute([id])?;
        }
        tx.execute(
            "UPDATE dag_bundle SET last_refreshed=?,version=coalesce(?,version) WHERE name=?",
            params![
                scan.started.format("%Y-%m-%d %H:%M:%S%.6f").to_string(),
                scan.version.version,
                scan.name
            ],
        )?;
    }
    // Fresh snapshots reactivate their own IDs, including moves between files.
    crate::dag_store::store_scan(
        &tx,
        snapshots,
        scan,
        compress,
        secret_cipher(keys)?.as_ref(),
        hash,
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn queue_inline_task(
    database: &str,
    id: &str,
    method: Option<&str>,
    kwargs: Option<&str>,
) -> Result<(), Error> {
    let db = open_database(database)?;
    let changed = db.execute(
        "UPDATE task_instance SET state='queued',queued_dttm=CURRENT_TIMESTAMP,
        updated_at=CURRENT_TIMESTAMP,next_method=?,next_kwargs=?,trigger_id=NULL,trigger_timeout=NULL
        WHERE id=? AND working_set IS TRUE AND (? IS NULL OR state='deferred')",
        params![method,kwargs,id,method])?;
    if changed != 1 {
        return Err(Error::Invalid("cannot queue inactive task attempt"));
    }
    Ok(())
}

type Workload = (String, String, String, crate::local_dags::BundleVersion);

fn workload(db: &Connection, id: &str) -> rusqlite::Result<Option<Workload>> {
    db.query_row(
        "SELECT json_object('id',t.id,'task_id',t.task_id,'dag_id',t.dag_id,'run_id',t.run_id,
           'try_number',t.try_number,'dag_version_id',t.dag_version_id,'queue',t.queue,
           'pool_slots',t.pool_slots,'priority_weight',coalesce(t.priority_weight,0),
           'map_index',t.region_index,'region_id',CASE WHEN t.region_index>=0 THEN t.region_id END,
           'region_index',CASE WHEN t.region_index>=0 THEN t.region_index END,
           'context_carrier',json(t.context_carrier)),coalesce(dag_json(s.data,s.data_compressed)->>'$.dag.relative_fileloc',d.relative_fileloc),coalesce(v.bundle_name,d.bundle_name),t.state,v.bundle_version,v.version_data
         FROM task_instance t JOIN dag d USING(dag_id)
         LEFT JOIN dag_version v ON v.id=t.dag_version_id
         LEFT JOIN serialized_dag s ON s.dag_version_id=v.id WHERE t.id=? AND t.state IN ('queued','skipped')",
        [id],
        |r| match r.get::<_, String>(3)?.as_str() {
            "skipped" => Ok(None),
            _ => Ok(Some((r.get(0)?, r.get(1)?, r.get(2)?,crate::local_dags::BundleVersion{version:r.get(4)?,data:r.get(5)?}))),
        },
    )
}

// A worker exit alone cannot establish success. Preserve committed outcomes,
// including when the process exited abnormally after committing.
fn finish_worker(db: &Connection, id: &str) -> Result<(), Error> {
    db.execute("UPDATE task_instance SET state='failed',end_date=CURRENT_TIMESTAMP,
        updated_at=CURRENT_TIMESTAMP WHERE id=? AND working_set IS TRUE AND state IN ('queued','running')",
        [id])?;
    Ok(())
}

pub(crate) fn local_workload(database: &str, id: &str) -> Result<Option<Workload>, Error> {
    Ok(workload(&open_database(database)?, id)?)
}

pub(crate) fn run_worker(
    database: &str,
    run: i64,
    id: &str,
    python: &std::path::Path,
) -> Result<(), Error> {
    let status = std::process::Command::new(python)
        .args([
            "-m",
            "riir_airflow",
            "task-worker",
            database,
            &run.to_string(),
            id,
        ])
        .status();
    finish_worker(&open_database(database)?, id)?;
    status.map_err(|e| Error::Unsupported(format!("Cannot launch task worker: {e}")))?;
    Ok(())
}

pub(crate) fn run_tasks<R: Runtime>(
    database: &str,
    run: i64,
    graph: HashMap<String, Task>,
    external: bool,
    runtime: &R,
) -> Result<(), R::Failure> {
    // Ordinary teardowns neither decide the outcome nor mask upstream failures.
    // Airflow falls back to physical leaves for a teardown-only DAG.
    let teardown_only = graph.values().all(|task| !task.counts_for_run());
    let candidates = graph
        .iter()
        .filter(|(_, task)| teardown_only || task.counts_for_run());
    let mut leaves: HashSet<_> = candidates.clone().map(|(id, _)| id).collect();
    for (_, task) in candidates {
        for parent in &task.parents {
            leaves.remove(parent);
        }
    }
    let mut db = open_database(database)?;
    let mut pending = HashSet::new();
    loop {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::Sql)?;
        let slots = read_slots(&tx, run).map_err(Error::Sql)?;
        if slots.iter().map(|s| &s.task).collect::<HashSet<_>>().len() != graph.len() {
            return Err(Error::Invalid("unexpected DAG test working set").into());
        }
        let mut retry_in = f64::INFINITY;
        let mut ready = vec![];
        let mut changed = false;
        let mut done = true;
        let mut failed = false;
        for slot in &slots {
            let task = graph
                .get(&slot.task)
                .ok_or(Error::Invalid("unknown task"))?;
            match slot.state.as_deref() {
                Some("failed" | "upstream_failed") => failed |= leaves.contains(&slot.task),
                Some("skipped" | "success") => (),
                Some("queued" | "running") => done = false,
                None | Some("up_for_retry") => {
                    done = false;
                    if slot.state.is_some() {
                        let delay = remaining_delay(&tx, runtime, slot)?;
                        if delay > 0. {
                            retry_in = retry_in.min(delay);
                            continue;
                        }
                    }
                    // Once a group parent has expanded, apply its skip decisions
                    // to matching indices, never to the entire child placeholder.
                    if slot.index < 0
                        && task.group.is_some()
                        && slots.iter().any(|parent| {
                            parent.index >= 0
                                && task.parents.contains(&parent.task)
                                && graph
                                    .get(&parent.task)
                                    .is_some_and(|source| source.group == task.group)
                        })
                    {
                        expand(&tx, run, runtime.expand_input(&slot.task)?, slot)?;
                        changed = true;
                        continue;
                    }
                    if let Some(state) = slot.next(&graph, &slots)? {
                        if state == "queued" && task.mapped && slot.index < 0 {
                            expand(&tx, run, runtime.expand_input(&slot.task)?, slot)?;
                        } else if state == "queued" && !external && runtime.matches(&slot.task)? {
                            tx.execute("UPDATE task_instance SET state='success',try_number=max(1,try_number),
                                start_date=CURRENT_TIMESTAMP,end_date=CURRENT_TIMESTAMP,
                                updated_at=CURRENT_TIMESTAMP,duration=0 WHERE id=?",[&slot.id]).map_err(Error::Sql)?;
                        } else if state == "queued" {
                            tx.execute("UPDATE task_instance SET state='queued',try_number=max(1,try_number),retry_at=NULL,
                                scheduled_dttm=CURRENT_TIMESTAMP,queued_dttm=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP WHERE id=?",
                                [&slot.id]).map_err(Error::Sql)?;
                            ready.push(&slot.id);
                        } else {
                            tx.execute("UPDATE task_instance SET state=?,start_date=CURRENT_TIMESTAMP,
                                end_date=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP,duration=0 WHERE id=?",
                                params![state,slot.id]).map_err(Error::Sql)?;
                        }
                        changed = true;
                    }
                }
                Some(state) => {
                    return Err(
                        Error::Unsupported(format!("unsupported DAG test state {state}")).into(),
                    );
                }
            }
        }
        if done && pending.is_empty() {
            tx.execute("UPDATE dag_run SET state=?,end_date=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP,
                last_scheduling_decision=CURRENT_TIMESTAMP WHERE id=? AND state='running'",
                params![if failed {"failed"} else {"success"},run]).map_err(Error::Sql)?;
            tx.commit().map_err(Error::Sql)?;
            return Ok(());
        }
        tx.commit().map_err(Error::Sql)?;
        for id in ready {
            let Some((payload, path, bundle, _)) = workload(&db, id).map_err(Error::Sql)? else {
                continue;
            };
            runtime.dispatch(payload, path, bundle)?;
            if external {
                pending.insert(id.clone());
            }
        }
        if !pending.is_empty() {
            let mut finished = false;
            for id in runtime.heartbeat()? {
                if pending.remove(&id) {
                    finish_worker(&db, &id)?;
                    finished = true;
                }
            }

            if !finished && !changed {
                runtime.wait_for_worker()?;
            }
        } else if !changed && retry_in.is_finite() {
            runtime.wait_for_retry(retry_in)?;
        } else if !changed {
            return Err(Error::Invalid("DAG test cannot make progress").into());
        }
    }
}

pub(crate) struct ManualRun {
    pub dag: String,
    pub tasks: HashMap<String, String>,
    pub hash: String,
    pub bundle: String,
    pub start: String,
    pub logical: Option<String>,
    pub after: String,
    pub suffix: String,
    pub conf: String,
    pub user: String,
}

impl ManualRun {
    fn stored(&self, db: &Connection) -> Result<(String, String), Error> {
        Ok(db.query_row(
            "SELECT v.id,dag_json(s.data,s.data_compressed) FROM dag_version v JOIN serialized_dag s ON s.dag_version_id=v.id
             WHERE v.dag_id=?1 AND v.version_number=(SELECT max(version_number) FROM dag_version WHERE dag_id=?1)
             AND s.dag_hash=?2 AND v.bundle_name=?3",params![self.dag,self.hash,self.bundle],|r|Ok((r.get(0)?,r.get(1)?)))?)
    }

    pub fn create(
        self,
        database: &str,
        executor_config: impl Fn(&Value) -> pyo3::PyResult<Vec<u8>>,
        plugin_interval: impl FnOnce(&str, &Value, &str) -> pyo3::PyResult<(String, String)>,
    ) -> pyo3::PyResult<i64> {
        let db = open_database(database)?;
        let (version, data) = self.stored(&db)?;
        let payload: Value =
            serde_json::from_str(&data).map_err(|_| Error::Invalid("Invalid serialized DAG"))?;
        let dag = &payload["dag"];
        let mut tt = &dag["timetable"];
        if matches!(
            tt["__type"].as_str(),
            Some(
                "airflow.timetables.assets.AssetAndTimeSchedule"
                    | "airflow.timetables.assets.AssetOrTimeSchedule"
            )
        ) {
            tt = &tt["__var"]["timetable"];
        }
        let path = tt["__type"]
            .as_str()
            .ok_or(Error::Invalid("Invalid timetable"))?;
        let interval = match self.logical.as_deref() {
            None => None,
            Some(logical) if crate::scheduler::is_core_scheduling_class(path) => {
                Some(crate::dag_schedule::Schedule::read(dag)?.manual(logical)?)
            }
            Some(logical) => Some(plugin_interval(path, &tt["__var"], logical)?),
        };
        let mut configs = HashMap::new();
        for task in dag["tasks"].as_array().into_iter().flatten() {
            let op = &task["__var"];
            if let Some(config) = op
                .get("executor_config")
                .or_else(|| op["partial_kwargs"].get("executor_config"))
            {
                let task_id = op["task_id"]
                    .as_str()
                    .ok_or(Error::Invalid("Missing task identifier"))?;
                configs.insert(task_id, executor_config(config)?);
            }
        }
        Ok(self.insert(db, version, data, interval, configs)?)
    }

    fn insert(
        self,
        mut db: Connection,
        version: String,
        data: String,
        interval: Option<(String, String)>,
        configs: HashMap<&str, Vec<u8>>,
    ) -> Result<i64, Error> {
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Plugin code runs without holding a write lock. Reject concurrent reparses.
        let current = self.stored(&tx)?;
        if current.0 != version || current.1 != data {
            return Err(Error::Invalid("DAG changed during manual run creation"));
        }
        let (interval_start, interval_end) = interval.unzip();
        let run = if self.logical.is_some() {
            // The FK cascade also removes the old working set. A later failure
            // rolls back the replacement including all dependent rows.
            tx.execute(
                "DELETE FROM dag_run WHERE dag_id=? AND logical_date=?",
                params![self.dag, self.logical],
            )?;
            format!("manual__{}", self.suffix)
        } else {
            format!("manual__{}_{}", self.suffix, uuid::Uuid::now_v7().simple())
        };
        tx.execute("INSERT INTO dag_run(dag_id,run_id,run_type,state,triggered_by,triggering_user_name,
            logical_date,data_interval_start,data_interval_end,run_after,start_date,created_at,updated_at,
            conf,created_dag_version_id,log_template_id)
            VALUES(?1,?2,'manual','running','TEST','dag_test',?3,?8,?9,?4,?5,?5,?5,?6,?7,
            (SELECT max(id) FROM log_template))",
            params![self.dag,run,self.logical,self.after,self.start,self.conf,version,interval_start,interval_end])?;
        let id = tx.last_insert_rowid();
        let mut expected = self.tasks;
        let mut tasks = tx.prepare(
            "SELECT value->>'$.__var.task_id',value->'$.__var' FROM json_each(?,'$.dag.tasks')",
        )?;
        let mut insert=tx.prepare("INSERT INTO task_instance(id,dag_id,run_id,dag_version_id,task_id,
            try_number,max_tries,working_set,hostname,unixname,queue,pool,pool_slots,priority_weight,
            operator,custom_operator_name,is_stub,executor,executor_config,task_display_name)
            VALUES(?1,?2,?3,?4,?5,0,coalesce(?6->>'$.retries',0),1,'',?7,coalesce(?6->>'$.queue','default'),?9,
            coalesce(?6->>'$.pool_slots',1),coalesce(?6->>'$.priority_weight',1),?6->>'$.task_type',?6->>'$._operator_name',
            coalesce(?6->>'$.is_stub',0),coalesce(?6->>'$.executor',?6->>'$.partial_kwargs.executor'),
            ?8,coalesce(?6->>'$._task_display_name',?5))")?;
        for row in tasks.query_map([data], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })? {
            let (task, fields) = row?;
            let Some(pool) = expected.remove(&task) else {
                return Err(Error::Invalid("unexpected task in stored DAG"));
            };
            insert.execute(params![
                uuid::Uuid::now_v7().simple().to_string(),
                self.dag,
                run,
                version,
                task,
                fields,
                self.user,
                configs
                    .get(task.as_str())
                    .map_or(crate::scheduler::EMPTY_EXECUTOR_CONFIG, Vec::as_slice),
                pool
            ])?;
        }
        if !expected.is_empty() {
            return Err(Error::Invalid("missing task in stored DAG"));
        }
        drop(insert);
        drop(tasks);
        tx.commit()?;
        Ok(id)
    }
}

pub(crate) struct OutletEvent {
    pub name: String,
    pub uri: String,
    pub extra: String,
    pub partitions: Vec<String>,
}

pub(crate) enum InlineOutcome {
    Success(Vec<(String, String)>, Vec<OutletEvent>),
    SkipDownstream(Vec<(String, Option<i64>)>),
    Failed,
    Retry,
    Skipped,
}

pub(crate) fn inline_tasks(database: &str, run: i64) -> Result<String, Error> {
    Ok(open_database(database)?.query_row(
        "SELECT json_group_array(json_object('id',t.id,'task_id',t.task_id,'dag_id',t.dag_id,
          'run_id',t.run_id,'try_number',t.try_number,'max_tries',t.max_tries,'state',t.state,
          'map_index',t.region_index,'dag_version_id',t.dag_version_id)
          ORDER BY t.end_date DESC,t.rowid DESC) FROM task_instance t JOIN dag_run r USING(dag_id,run_id)
          WHERE r.id=? AND t.working_set",
        [run],
        |r| r.get(0),
    )?)
}

pub(crate) fn inline_run(database: &str, run: i64) -> Result<String, Error> {
    Ok(open_database(database)?.query_row(
        "SELECT json_object('id',id,'dag_id',dag_id,'run_id',run_id,'state',state,
        'logical_date',logical_date,'data_interval_start',data_interval_start,
        'data_interval_end',data_interval_end,'start_date',start_date,'end_date',end_date,
        'run_after',run_after,'clear_number',clear_number,'run_type',run_type,
        'triggering_user_name',triggering_user_name,'partition_key',partition_key,
        'partition_date',partition_date,'conf',json(conf),'note',NULL,
        'consumed_asset_events',json('[]')) FROM dag_run WHERE id=?",
        [run],
        |row| row.get(0),
    )?)
}

pub(crate) fn run_inline<E: From<Error>>(
    database: &str,
    id: &str,
    execute: impl FnOnce(bool) -> Result<InlineOutcome, E>,
) -> Result<Option<InlineOutcome>, E> {
    let mut db = open_database(database)?;
    if db.execute("UPDATE task_instance SET state='running',start_date=strftime('%Y-%m-%d %H:%M:%f','now'),
        updated_at=CURRENT_TIMESTAMP,pid=? WHERE id=? AND working_set AND state='queued'",
        params![std::process::id(),id]).map_err(Error::Sql)? != 1 {
        if db.query_row("SELECT EXISTS(SELECT 1 FROM task_instance WHERE id=? AND working_set AND state='skipped')", [id], |r| r.get::<_, bool>(0)).map_err(Error::Sql)? {
            return Ok(None);
        }
        return Err(Error::Invalid("inactive inline task").into());
    }
    // User code must run outside the SQLite write transaction.
    let can_retry = db
        .query_row(
            "SELECT try_number<=max_tries FROM task_instance WHERE id=?",
            [id],
            |r| r.get(0),
        )
        .map_err(Error::Sql)?;
    let outcome = execute(can_retry);
    let state = match &outcome {
        Ok(InlineOutcome::Success(..) | InlineOutcome::SkipDownstream(_)) => "success",
        Ok(InlineOutcome::Skipped) => "skipped",
        _ => "failed",
    };
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Error::Sql)?;
    if tx.execute("UPDATE task_instance SET state=?,end_date=strftime('%Y-%m-%d %H:%M:%f','now'),
        duration=max(0,unixepoch('now','subsec')-unixepoch(start_date,'subsec')),updated_at=CURRENT_TIMESTAMP
        WHERE id=? AND working_set AND state='running'",params![state,id]).map_err(Error::Sql)? != 1 {
        return Err(Error::Invalid("inline attempt no longer running").into());
    }
    if let Ok(InlineOutcome::Retry) = &outcome {
        let index = tx
            .query_row(
                "UPDATE task_instance SET state='up_for_retry',working_set=NULL,archived_reason='retry'
             WHERE id=? RETURNING region_index",
                [id],
                |r| r.get(0),
            )
            .map_err(Error::Sql)?;
        copy_instance(&tx, id, index, true)?;
    }
    if let Ok(InlineOutcome::SkipDownstream(tasks)) = &outcome {
        for (task, index) in tasks {
            tx.execute(
                "UPDATE task_instance SET state='skipped',start_date=CURRENT_TIMESTAMP,
                end_date=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP
                WHERE (dag_id,run_id)=(SELECT dag_id,run_id FROM task_instance WHERE id=?1)
                AND task_id=?2 AND (?3 IS NULL OR region_index=?3) AND working_set
                AND (state IS NULL OR state IN ('queued','up_for_retry'))",
                params![id, task, index],
            )
            .map_err(Error::Sql)?;
        }
    }
    if let Ok(InlineOutcome::Success(values, events)) = &outcome {
        for event in events {
            for index in 0..event.partitions.len().max(1) {
                publish_event(
                    &tx,
                    id,
                    event,
                    event.partitions.get(index).map(String::as_str),
                )?;
            }
        }
        for (key, value) in values {
            write_xcom(&tx, id, key, value)?;
        }
    }
    tx.commit().map_err(Error::Sql)?;
    outcome.map(Some)
}

fn publish_event(
    db: &Connection,
    id: &str,
    event: &OutletEvent,
    partition: Option<&str>,
) -> Result<(), Error> {
    let event_id:i64=db.query_row("INSERT INTO asset_event(asset_id,extra,source_task_id,source_dag_id,source_run_id,source_task_instance_id,source_map_index,timestamp,partition_key)
        SELECT a.id,json(?),t.task_id,t.dag_id,t.run_id,t.id,t.region_index,strftime('%Y-%m-%d %H:%M:%f','now'),?
        FROM task_instance t JOIN asset a ON a.name=? AND a.uri=? JOIN asset_active USING(name,uri)
        WHERE t.id=? RETURNING id",params![event.extra,partition,event.name,event.uri,id],|r|r.get(0))?;
    db.execute("INSERT INTO asset_dag_run_queue(target_dag_id,asset_event_id,asset_id,created_at)
        SELECT DISTINCT d.dag_id,e.id,e.asset_id,e.timestamp FROM asset_event e
        JOIN dag_schedule_asset_reference r ON r.asset_id=e.asset_id
        JOIN task_outlet_asset_reference o ON o.asset_id=e.asset_id AND o.dag_id=e.source_dag_id AND o.task_id=e.source_task_id
        JOIN dag d ON d.dag_id=r.dag_id JOIN dag s ON s.dag_id=e.source_dag_id
        LEFT JOIN dag_bundle_team p ON p.dag_bundle_name=s.bundle_name
        LEFT JOIN dag_bundle_team c ON c.dag_bundle_name=d.bundle_name
        WHERE e.id=? AND NOT d.is_stale AND NOT d.is_paused AND NOT d.is_draining
        AND (c.team_name IS NULL OR c.team_name=p.team_name OR (p.team_name IS NULL AND r.allow_global_producers)
            OR p.team_name IN (SELECT value FROM json_each(r.allow_producer_teams)))
        AND ((c.team_name IS NULL AND o.allow_global_consumers) OR (c.team_name IS NOT NULL AND
            (c.team_name=p.team_name OR coalesce(json_type(o.allow_consumer_teams),'null')='null'
            OR c.team_name IN (SELECT value FROM json_each(o.allow_consumer_teams)))))",[event_id])?;
    Ok(())
}

fn write_xcom(db: &Connection, id: &str, key: &str, value: &str) -> Result<(), Error> {
    db.execute("INSERT INTO xcom_v2(id,task_instance_id,key,value,timestamp,dag_result)
        VALUES(?,?,?,json(?),CURRENT_TIMESTAMP,0)
        ON CONFLICT(task_instance_id,key) DO UPDATE SET value=excluded.value,timestamp=excluded.timestamp",
        params![uuid::Uuid::now_v7().simple().to_string(),id,key,value])?;
    Ok(())
}

pub(crate) struct InlineInstance {
    pub database: String,
    pub id: String,
    pub task: String,
    pub dag: String,
    pub run: String,
}

pub(crate) struct TaskConnection {
    pub conn_type: Option<String>,
    pub description: Option<String>,
    pub host: Option<String>,
    pub schema: Option<String>,
    pub login: Option<String>,
    pub password: Option<String>,
    pub port: Option<i64>,
    pub extra: Option<String>,
}

fn read_secret(
    value: Option<String>,
    encrypted: Option<bool>,
    keys: &str,
) -> Result<Option<String>, Error> {
    if encrypted != Some(true) {
        return Ok(value);
    }
    let cipher = secret_cipher(keys)?.ok_or(Error::Invalid("Missing Fernet key"))?;
    value
        .map(|token| {
            let bytes = cipher
                .decrypt(&token)
                .map_err(|_| Error::Invalid("Cannot decrypt secret"))?;
            String::from_utf8(bytes).map_err(|_| Error::Invalid("Invalid secret encoding"))
        })
        .transpose()
}

pub(crate) fn secret_cipher(keys: &str) -> Result<Option<fernet::MultiFernet>, Error> {
    if keys.is_empty() {
        return Ok(None);
    }
    let keys = keys
        .split(',')
        .map(|key| fernet::Fernet::new(key).ok_or(Error::Invalid("Invalid Fernet key")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(fernet::MultiFernet::new(keys)))
}

impl InlineInstance {
    pub fn set_variable(
        &self,
        key: &str,
        value: String,
        description: Option<String>,
        keys: &str,
    ) -> Result<(), Error> {
        let cipher = secret_cipher(keys)?;
        let stored = match &cipher {
            Some(cipher) => cipher.encrypt(value.as_bytes()),
            None => value,
        };
        let db = open_database(&self.database)?;
        let changed = db.execute(
            "INSERT INTO variable(key,val,description,is_encrypted)
             SELECT ?,?,?,? FROM task_instance WHERE id=? AND working_set AND state='running'
             ON CONFLICT(key) DO UPDATE SET val=excluded.val, description=excluded.description,
                is_encrypted=excluded.is_encrypted WHERE variable.team_name IS NULL",
            params![key, stored, description, cipher.is_some(), self.id],
        )?;
        if changed != 1 {
            return Err(Error::Invalid(
                "Variable write outside active task or team scope",
            ));
        }
        Ok(())
    }

    pub fn variable(&self, key: &str, keys: &str) -> Result<Option<String>, Error> {
        let db = open_database(&self.database)?;
        let (value, encrypted): (Option<String>, Option<bool>) = db.query_row(
            "SELECT v.val, v.is_encrypted FROM task_instance t
             LEFT JOIN variable v ON v.key = ? AND v.team_name IS NULL
             WHERE t.id = ? AND t.working_set AND t.state = 'running'",
            params![key, self.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        read_secret(value, encrypted, keys)
    }

    pub fn connection(&self, id: &str, keys: &str) -> Result<Option<TaskConnection>, Error> {
        let db = open_database(&self.database)?;
        let (mut conn, password, extra) = db.query_row(
            "SELECT c.conn_type,c.description,c.host,c.schema,c.login,c.password,c.port,c.extra,
                    c.is_encrypted,c.is_extra_encrypted
             FROM task_instance t LEFT JOIN connection c ON c.conn_id=? AND c.team_name IS NULL
             WHERE t.id=? AND t.working_set AND t.state='running'",
            params![id, self.id],
            |row| {
                Ok((
                    TaskConnection {
                        conn_type: row.get(0)?,
                        description: row.get(1)?,
                        host: row.get(2)?,
                        schema: row.get(3)?,
                        login: row.get(4)?,
                        password: row.get(5)?,
                        port: row.get(6)?,
                        extra: row.get(7)?,
                    },
                    row.get(8)?,
                    row.get(9)?,
                ))
            },
        )?;
        if conn.conn_type.is_none() {
            return Ok(None);
        }
        conn.password = read_secret(conn.password, password, keys)?;
        conn.extra = read_secret(conn.extra, extra, keys)?;
        Ok(Some(conn))
    }

    pub fn push(&self, key: &str, value: &str) -> Result<(), Error> {
        let mut db = open_database(&self.database)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !tx.query_row("SELECT EXISTS(SELECT 1 FROM task_instance WHERE id=? AND working_set AND state='running')",[&self.id],|r|r.get::<_,bool>(0))?{
            return Err(Error::Invalid("inactive XCom writer"));
        }
        write_xcom(&tx, &self.id, key, value)?;
        tx.commit()?;
        Ok(())
    }

    pub fn pull(
        &self,
        task: &str,
        dag: Option<&str>,
        run: Option<&str>,
        key: &str,
        prior: bool,
        index: i64,
    ) -> Result<Option<String>, Error> {
        use rusqlite::OptionalExtension;
        Ok(open_database(&self.database)?.query_row(
            "SELECT CAST(x.value AS TEXT) FROM xcom_v2 x JOIN task_instance t ON t.id=x.task_instance_id
            JOIN dag_run r USING(dag_id,run_id)
            WHERE t.dag_id=?1 AND t.task_id=?2 AND t.working_set AND t.region_index=?3 AND x.key=?4
            AND (t.run_id=?5 OR (?6 AND r.logical_date < (SELECT logical_date FROM dag_run WHERE dag_id=?1 AND run_id=?5)))
            ORDER BY (t.run_id=?5) DESC,r.logical_date DESC LIMIT 1",
            params![dag.unwrap_or(&self.dag),task,index,key,run.unwrap_or(&self.run),prior],|r|r.get(0)
        ).optional()?)
    }
}
