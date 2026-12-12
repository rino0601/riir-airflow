//! Executor-backed DAG.test for a freshly created manual run. Literal mapped
//! groups already have physical slots when Airflow commits the new DagRun.
use std::collections::{HashMap, HashSet};

use pyo3::exceptions::{PyNotImplementedError, PyRuntimeError};
use pyo3::prelude::*;
use pyo3::types::PyDict;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::Value;

fn sql_error(error: rusqlite::Error) -> PyErr {
    PyRuntimeError::new_err(error.to_string())
}

struct Task {
    parents: HashSet<String>,
    leaf: bool,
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
        let mut waiting = false;
        let mut skipped = false;
        for parent in &task.parents {
            // Each mapped task has its own physical region. Only siblings in
            // the same mapped group share a logical expansion index.
            let paired =
                task.group.is_some() && graph.get(parent).is_some_and(|p| p.group == task.group);
            let mut found = false;
            for upstream in slots
                .iter()
                .filter(|s| s.task == *parent && (!paired || self.index == s.index))
            {
                found = true;
                match upstream.state.as_deref() {
                    Some("failed" | "upstream_failed") => return Ok(Some("upstream_failed")),
                    Some("skipped") => skipped = true,
                    Some("success") => skipped |= upstream.excludes(&self.task),
                    _ => waiting = true,
                }
            }
            if !found {
                return Err(PyNotImplementedError::new_err(
                    "unresolved mapped dependency",
                ));
            }
        }
        Ok(if waiting {
            None
        } else if skipped {
            Some("skipped")
        } else {
            Some("queued")
        })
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
) -> PyResult<()> {
    let mut graph = HashMap::new();
    for task in dag.getattr("tasks")?.try_iter()? {
        let task = task?;
        if !task.getattr("trigger_rule")?.eq("all_success")?
            || task.getattr("retries")?.is_truthy()?
        {
            return Err(PyNotImplementedError::new_err(
                "DAG test requires all_success and no retries",
            ));
        }
        let group = task.call_method0("get_closest_mapped_task_group")?;
        graph.insert(
            task.getattr("task_id")?.extract::<String>()?,
            Task {
                parents: task.getattr("upstream_task_ids")?.extract()?,
                leaf: task.getattr("downstream_task_ids")?.is_empty()?,
                group: if group.is_none() {
                    None
                } else {
                    group.getattr("group_id")?.extract()?
                },
                mapped: task.call_method0("get_needs_expansion")?.is_truthy()?,
            },
        );
    }
    let mut db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(sql_error)?;
    let mut pending = HashSet::new();
    loop {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let slots = read_slots(&tx, run).map_err(sql_error)?;
        if slots.iter().map(|s| &s.task).collect::<HashSet<_>>().len() != graph.len() {
            return Err(PyRuntimeError::new_err("unexpected DAG test working set"));
        }
        let mut ready = vec![];
        let mut changed = false;
        let mut done = true;
        let mut failed = false;
        for slot in &slots {
            let task = graph
                .get(&slot.task)
                .ok_or_else(|| PyRuntimeError::new_err("unknown task"))?;
            if task.mapped != (slot.index >= 0) {
                return Err(PyNotImplementedError::new_err(
                    "only literal mapping is supported",
                ));
            }
            match slot.state.as_deref() {
                Some("failed" | "upstream_failed") => failed |= task.leaf,
                Some("skipped" | "success") => (),
                Some("queued" | "running") => done = false,
                None => {
                    done = false;
                    if let Some(state) = slot.next(&graph, &slots)? {
                        if state == "queued" {
                            tx.execute("UPDATE task_instance SET state='queued',try_number=max(1,try_number),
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
            pending.insert(id.clone());
        }
        if !pending.is_empty() {
            if !heartbeat(&db, executor, &mut pending)? && !changed {
                wait.call1((executor,))?;
            }
        } else if !changed {
            return Err(PyRuntimeError::new_err("DAG test cannot make progress"));
        }
    }
}
