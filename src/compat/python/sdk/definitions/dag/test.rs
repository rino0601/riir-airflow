//! DAG.test scheduling for a fresh, isolated Airflow test run.
use std::collections::{HashMap, HashSet};

use pyo3::exceptions::{PyNotImplementedError, PyRuntimeError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::Value;

use super::{Obj, attr};

#[pyfunction(signature=(dag,*args,**kwargs))]
pub(super) fn test<'p>(
    dag: Obj<'p>,
    args: &Bound<'p, PyTuple>,
    kwargs: Option<&Bound<'p, PyDict>>,
) -> PyResult<Obj<'p>> {
    let py = dag.py();
    let mut all = vec![dag];
    all.extend(args.iter());
    attr(py, "riir_airflow._dag_test", "_run_test")?.call(PyTuple::new(py, all)?, kwargs)
}

fn sql_error(error: rusqlite::Error) -> PyErr {
    PyRuntimeError::new_err(error.to_string())
}

struct Task {
    parents: HashSet<String>,
    rule: String,
    setup: bool,
    counts_for_run: bool,
    mapped: bool,
    group: Option<String>,
}

struct Slot {
    id: String,
    task: String,
    index: i64,
    state: Option<String>,
    decision: Value,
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
    ) -> PyResult<Option<&'static str>> {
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
                .ok_or_else(|| PyRuntimeError::new_err("unknown upstream task"))?;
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
                return Err(PyRuntimeError::new_err("unresolved mapped dependency"));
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
                return Err(PyNotImplementedError::new_err(format!(
                    "unknown trigger rule {rule}"
                )));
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

// Runtime mapping starts with one placeholder per physical region. Use the
// producer's committed XCom metadata, without loading its return value.
fn input_length(db: &Connection, run: i64, value: &Bound<'_, PyAny>) -> PyResult<usize> {
    let py = value.py();
    let args = py.import("airflow.sdk.definitions.xcom_arg")?;
    if value.is_instance(&args.getattr("PlainXComArg")?)? {
        let id = value
            .getattr("operator")?
            .getattr("task_id")?
            .extract::<String>()?;
        let key = value.getattr("key")?.extract::<String>()?;
        return db
            .query_row(
                "SELECT CASE WHEN max(t.region_index)>=0 THEN count(x.id)
 ELSE coalesce(max(x.mapped_length),max(json_array_length(x.value)),0) END
 FROM dag_run r JOIN task_instance t USING(dag_id,run_id)
 LEFT JOIN xcom_v2 x ON x.task_instance_id=t.id AND x.key=?
 WHERE r.id=? AND t.task_id=? AND t.working_set IS TRUE AND t.state='success'",
                params![key, run, id],
                |r| r.get(0),
            )
            .map_err(sql_error);
    }
    if value.is_instance(&args.getattr("MapXComArg")?)? {
        return input_length(db, run, &value.getattr("arg")?);
    }
    if value.is_instance(&args.getattr("ConcatXComArg")?)?
        || value.is_instance(&args.getattr("ZipXComArg")?)?
    {
        let lengths = value
            .getattr("args")?
            .try_iter()?
            .map(|v| input_length(db, run, &v?))
            .collect::<PyResult<Vec<_>>>()?;
        if !value.hasattr("fillvalue")? {
            return Ok(lengths.into_iter().sum());
        }
        let shortest = value.getattr("fillvalue")?.is(py
            .import("airflow.sdk.definitions._internal.types")?
            .getattr("NOTSET")?);
        return Ok(if shortest {
            lengths.into_iter().min()
        } else {
            lengths.into_iter().max()
        }
        .unwrap_or(0));
    }
    value.len()
}

fn expand(db: &Connection, run: i64, dag: &Bound<'_, PyAny>, slot: &Slot) -> PyResult<()> {
    let task = dag.call_method1("get_task", (&slot.task,))?;
    let input = if task.hasattr("_get_specified_expand_input")? {
        task.call_method0("_get_specified_expand_input")?
    } else {
        task.call_method0("get_closest_mapped_task_group")?
            .getattr("_expand_input")?
    };
    let value = input.getattr("value")?;
    let count = if let Ok(d) = value.cast::<PyDict>() {
        d.iter().try_fold(1usize, |n, (_, v)| {
            n.checked_mul(input_length(db, run, &v)?)
                .ok_or_else(|| PyRuntimeError::new_err("mapped length overflow"))
        })?
    } else {
        input_length(db, run, &value)?
    };
    if count == 0 {
        db.execute("UPDATE task_instance SET state='skipped',start_date=CURRENT_TIMESTAMP,end_date=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP WHERE id=?", [&slot.id]).map_err(sql_error)?;
        return Ok(());
    }
    db.execute(
        "UPDATE task_instance SET region_index=0 WHERE id=?",
        [&slot.id],
    )
    .map_err(sql_error)?;
    let mut insert = db.prepare(
        "INSERT INTO task_instance
 (id,region_index,task_id,dag_id,run_id,region_id,try_number,max_tries,working_set,
     hostname,unixname,pool,pool_slots,queue,priority_weight,operator,custom_operator_name,
     is_stub,executor,executor_config,updated_at,context_carrier,task_display_name,dag_version_id)
 SELECT ?,?,task_id,dag_id,run_id,region_id,try_number,max_tries,working_set,
     hostname,unixname,pool,pool_slots,queue,priority_weight,operator,custom_operator_name,
     is_stub,executor,executor_config,CURRENT_TIMESTAMP,context_carrier,task_display_name,dag_version_id
 FROM task_instance WHERE id=?").map_err(sql_error)?;
    for index in 1..count {
        let id = uuid::Uuid::now_v7().simple().to_string();
        insert
            .execute(params![id, index, slot.id])
            .map_err(sql_error)?;
    }
    Ok(())
}

fn remaining_delay(db: &Connection, dag: &Bound<'_, PyAny>, slot: &Slot) -> PyResult<f64> {
    let task = dag.call_method1("get_task", (&slot.task,))?;
    let (deadline, seconds, attempt, logical): (Option<f64>, Option<f64>, i64, Option<String>) = db
        .query_row(
            "SELECT unixepoch(t.retry_at,'subsec')-unixepoch('now','subsec'),
 t.retry_delay_override,t.try_number-1,r.logical_date
 FROM task_instance t JOIN dag_run r USING(dag_id,run_id) WHERE t.id=?",
            [&slot.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(sql_error)?;
    if let Some(remaining) = deadline {
        return Ok(remaining);
    }
    let delay = if let Some(seconds) = seconds {
        seconds
    } else {
        let mut delay = task
            .getattr("retry_delay")?
            .call_method0("total_seconds")?
            .extract::<f64>()?;
        let factor = task
            .getattr("retry_exponential_backoff")?
            .extract::<f64>()?;
        if factor > 0. && factor != 1. {
            let py = dag.py();
            let cap = py
                .import("airflow.sdk.definitions._internal.abstractoperator")?
                .getattr("MAX_RETRY_DELAY")?
                .extract::<f64>()?;
            let min = (delay * factor.powf((attempt - 1) as f64))
                .ceil()
                .clamp(1., cap) as u64;
            let date = py
                .import("riir_airflow._dag_test")?
                .call_method1("_datetime", (logical,))?;
            let seed = format!("{}#{}#{date}#{attempt}", dag.getattr("dag_id")?, slot.task);
            let digest = py
                .import("hashlib")?
                .call_method1("sha1", (seed.as_bytes(),))?
                .call_method0("digest")?
                .extract::<Vec<u8>>()?;
            let jitter = digest
                .iter()
                .fold(0u64, |acc, b| (acc * 256 + u64::from(*b)) % min);
            delay = cap.min((min + jitter) as f64);
            let max = task.getattr("max_retry_delay")?;
            if max.is_truthy()? {
                delay = delay.min(max.call_method0("total_seconds")?.extract()?)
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
    .map_err(sql_error)?;
    db.query_row("SELECT unixepoch(retry_at,'subsec')-unixepoch('now','subsec') FROM task_instance WHERE id=?", [&slot.id],|r|r.get(0)).map_err(sql_error)
}

fn open_database(database: &str) -> PyResult<Connection> {
    let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(sql_error)?;
    // Airflow retains pooled Python SQLite connections across DAG.test calls.
    // Let their SQLite runtime own the final WAL checkpoint and unlink.
    db.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .map_err(sql_error)?;
    Ok(db)
}

#[pyfunction(signature=(database,id,method=None,kwargs=None))]
pub(crate) fn _queue_inline_task(
    database: &str,
    id: &str,
    method: Option<&str>,
    kwargs: Option<&str>,
) -> PyResult<()> {
    let db = open_database(database)?;
    let changed = db.execute(
        "UPDATE task_instance SET state='queued',queued_dttm=CURRENT_TIMESTAMP,
        updated_at=CURRENT_TIMESTAMP,next_method=?,next_kwargs=?,trigger_id=NULL,trigger_timeout=NULL
        WHERE id=? AND working_set IS TRUE AND (? IS NULL OR state='deferred')",
        params![method,kwargs,id,method]).map_err(sql_error)?;
    if changed != 1 {
        return Err(PyRuntimeError::new_err(
            "cannot queue inactive task attempt",
        ));
    }
    Ok(())
}

fn dispatch(
    db: &Connection,
    id: &str,
    executor: &Bound<'_, PyAny>,
    queue: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let (payload, path, bundle): (String, String, String) = db
        .query_row(
            "SELECT json_object('id',t.id,'task_id',t.task_id,'dag_id',t.dag_id,'run_id',t.run_id,
           'try_number',t.try_number,'dag_version_id',t.dag_version_id,'queue',t.queue,
           'pool_slots',t.pool_slots,'priority_weight',coalesce(t.priority_weight,0),
           'map_index',t.region_index,'region_id',CASE WHEN t.region_index>=0 THEN t.region_id END,
           'region_index',CASE WHEN t.region_index>=0 THEN t.region_index END,
           'context_carrier',json(t.context_carrier)),d.relative_fileloc,d.bundle_name
         FROM task_instance t JOIN dag d USING(dag_id) WHERE t.id=? AND t.state='queued'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(sql_error)?;
    queue.call1((executor, payload, path, bundle))?;
    Ok(())
}

fn heartbeat(
    db: &Connection,
    executor: &Bound<'_, PyAny>,
    pending: &mut HashSet<String>,
) -> PyResult<bool> {
    executor.call_method0("heartbeat")?;
    let events = executor.call_method0("get_event_buffer")?;
    let mut finished = false;
    for (key, event) in events.cast::<PyDict>()?.iter() {
        let state: String = event.get_item(0)?.extract()?;
        if !matches!(state.as_str(), "success" | "failed") {
            continue;
        }
        let id: String = key.getattr("id")?.getattr("hex")?.extract()?;
        if pending.remove(&id) {
            // A successful worker exit alone cannot establish task success.
            // Preserve the terminal result committed through the execution API.
            db.execute("UPDATE task_instance SET state='failed',end_date=CURRENT_TIMESTAMP,
                updated_at=CURRENT_TIMESTAMP WHERE id=? AND working_set IS TRUE AND state IN ('queued','running')",
                [id]).map_err(sql_error)?;
            finished = true;
        }
    }
    Ok(finished)
}

#[pyfunction]
pub(crate) fn _run_test_tasks(
    database: &str,
    run: i64,
    dag: &Bound<'_, PyAny>,
    executor: &Bound<'_, PyAny>,
    queue: &Bound<'_, PyAny>,
    wait: &Bound<'_, PyAny>,
    pattern: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let mut graph = HashMap::new();
    for task in dag.getattr("tasks")?.try_iter()? {
        let task = task?;
        let group = task.call_method0("get_closest_mapped_task_group")?;
        graph.insert(
            task.getattr("task_id")?.extract::<String>()?,
            Task {
                rule: task.getattr("trigger_rule")?.extract()?,
                setup: task.getattr("is_setup")?.is_truthy()?,
                parents: task.getattr("upstream_task_ids")?.extract()?,
                counts_for_run: !task.getattr("is_teardown")?.is_truthy()?
                    || task.getattr("on_failure_fail_dagrun")?.is_truthy()?,
                group: if group.is_none() {
                    None
                } else {
                    group.getattr("group_id")?.extract()?
                },
                mapped: task.call_method0("get_needs_expansion")?.is_truthy()?,
            },
        );
    }
    // Ordinary teardowns neither decide the outcome nor mask upstream failures.
    // Airflow falls back to physical leaves for a teardown-only DAG.
    let teardown_only = graph.values().all(|task| !task.counts_for_run);
    let candidates = graph
        .iter()
        .filter(|(_, task)| teardown_only || task.counts_for_run);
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
            .map_err(sql_error)?;
        let slots = read_slots(&tx, run).map_err(sql_error)?;
        if slots.iter().map(|s| &s.task).collect::<HashSet<_>>().len() != graph.len() {
            return Err(PyRuntimeError::new_err("unexpected DAG test working set"));
        }
        let mut retry_in = f64::INFINITY;
        let mut ready = vec![];
        let mut changed = false;
        let mut done = true;
        let mut failed = false;
        for slot in &slots {
            let task = graph
                .get(&slot.task)
                .ok_or_else(|| PyRuntimeError::new_err("unknown task"))?;
            match slot.state.as_deref() {
                Some("failed" | "upstream_failed") => failed |= leaves.contains(&slot.task),
                Some("skipped" | "success") => (),
                Some("queued" | "running") => done = false,
                None | Some("up_for_retry") => {
                    done = false;
                    if slot.state.is_some() {
                        let delay = remaining_delay(&tx, dag, slot)?;
                        if delay > 0. {
                            retry_in = retry_in.min(delay);
                            continue;
                        }
                    }
                    if let Some(state) = slot.next(&graph, &slots)? {
                        if state == "queued" && task.mapped && slot.index < 0 {
                            expand(&tx, run, dag, slot)?;
                        } else if state == "queued"
                            && executor.is_none()
                            && !pattern.is_none()
                            && !pattern.call_method1("fullmatch", (&slot.task,))?.is_none()
                        {
                            tx.execute("UPDATE task_instance SET state='success',try_number=max(1,try_number),
                                start_date=CURRENT_TIMESTAMP,end_date=CURRENT_TIMESTAMP,
                                updated_at=CURRENT_TIMESTAMP,duration=0 WHERE id=?",[&slot.id]).map_err(sql_error)?;
                        } else if state == "queued" {
                            tx.execute("UPDATE task_instance SET state='queued',try_number=max(1,try_number),retry_at=NULL,
                                scheduled_dttm=CURRENT_TIMESTAMP,queued_dttm=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP WHERE id=?",
                                [&slot.id]).map_err(sql_error)?;
                            ready.push(&slot.id);
                        } else {
                            tx.execute("UPDATE task_instance SET state=?,start_date=CURRENT_TIMESTAMP,
                                end_date=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP,duration=0 WHERE id=?",
                                params![state,slot.id]).map_err(sql_error)?;
                        }
                        changed = true;
                    }
                }
                Some(state) => {
                    return Err(PyNotImplementedError::new_err(format!(
                        "unsupported DAG test state {state}"
                    )));
                }
            }
        }
        if done && pending.is_empty() {
            tx.execute("UPDATE dag_run SET state=?,end_date=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP,
                last_scheduling_decision=CURRENT_TIMESTAMP WHERE id=? AND state='running'",
                params![if failed {"failed"} else {"success"},run]).map_err(sql_error)?;
            tx.commit().map_err(sql_error)?;
            return Ok(());
        }
        tx.commit().map_err(sql_error)?;
        for id in ready {
            dispatch(&db, id, executor, queue)?;
            if !executor.is_none() {
                pending.insert(id.clone());
            }
        }
        if !pending.is_empty() {
            if !heartbeat(&db, executor, &mut pending)? && !changed {
                wait.call1((executor,))?;
            }
        } else if !changed && retry_in.is_finite() {
            dag.py()
                .import("threading")?
                .call_method0("Event")?
                .call_method1("wait", (retry_in,))?;
        } else if !changed {
            return Err(PyRuntimeError::new_err("DAG test cannot make progress"));
        }
    }
}
