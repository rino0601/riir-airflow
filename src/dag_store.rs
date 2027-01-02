//! Airflow v3 DAG snapshots. The caller holds an immediate transaction.
use rusqlite::{OptionalExtension, Transaction, params};
use uuid::Uuid;

pub(crate) struct Snapshot {
    pub parse_duration: f64,
    pub custom: Option<crate::dag_schedule::Schedule>,
    pub id: String,
    pub bundle: String,
    pub data: String,
    pub hash: String,
    pub language: String,
    pub warnings: Vec<(String, String)>,
    pub source: String,
    pub source_hash: String,
    pub owner: String,
    pub paused: bool,
}

// Compression is a property of each stored version, independent of the current setting.
pub(crate) fn register_reader(db: &rusqlite::Connection) -> rusqlite::Result<()> {
    use rusqlite::{Error::UserFunctionError, functions::FunctionFlags};
    db.create_scalar_function(
        "dag_json",
        2,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        |ctx| {
            if let rusqlite::types::ValueRef::Blob(bytes) = ctx.get_raw(1) {
                let data = miniz_oxide::inflate::decompress_to_vec_zlib(bytes)
                    .map_err(|e| UserFunctionError(Box::new(e)))?;
                return String::from_utf8(data)
                    .map(Some)
                    .map_err(|e| UserFunctionError(Box::new(e)));
            }
            ctx.get::<Option<String>>(0)
        },
    )
}

type WatchedAssets = std::collections::BTreeSet<i64>;

fn key() -> String {
    Uuid::now_v7().simple().to_string()
}

pub(crate) fn store_scan(
    tx: &Transaction<'_>,
    snapshots: &mut [Snapshot],
    scan: &crate::local_dags::BundleRefresh,
    compress: bool,
    cipher: Option<&fernet::MultiFernet>,
    hash: impl Fn(String) -> Result<String, crate::dag_test::Error>,
) -> Result<(), crate::dag_test::Error> {
    let mut watchers = WatchedAssets::new();
    for snapshot in snapshots.iter_mut() {
        snapshot.write(tx, &scan.version, compress, &hash, &mut watchers)?;
    }
    let files = &scan.files;
    for file @ (bundle, path) in &files.parsed {
        let Some(trace) = files.errors.get(file) else {
            tx.execute(
                "DELETE FROM import_error WHERE bundle_name=?1 AND filename=?2",
                [bundle, path],
            )?;
            continue;
        };
        let updated = tx.execute(
            "UPDATE import_error SET timestamp=CURRENT_TIMESTAMP,source_reference=?2,stacktrace=?3
             WHERE bundle_name=?1 AND filename=?2",
            [bundle, path, trace],
        )?;
        if updated == 0 {
            tx.execute(
                "INSERT INTO import_error(timestamp,bundle_name,filename,source_reference,stacktrace)
                 VALUES(CURRENT_TIMESTAMP,?1,?2,?2,?3)",
                [bundle, path, trace],
            )?;
        }
        // Only a new snapshot of each DAG clears these flags on recovery.
        tx.execute(
            "UPDATE dag SET has_import_errors=1, is_stale=1
                 WHERE bundle_name=?1 AND relative_fileloc=?2",
            [bundle, path],
        )?;
    }
    // Eligibility depends on all references after the bundle has been refreshed.
    let mut stale = tx.prepare("SELECT dag_id FROM dag WHERE bundle_name=? AND is_stale")?;
    for id in stale.query_map([&scan.name], |row| row.get::<_, String>(0))? {
        collect_previous_watchers(tx, &id?, &mut watchers)?;
    }
    let now = scan.started.format("%Y-%m-%d %H:%M:%S%.6f").to_string();
    for asset in watchers {
        sync_watchers(tx, asset, &now, cipher)?;
    }
    Ok(())
}

fn collect_previous_watchers(
    tx: &Transaction<'_>,
    dag_id: &str,
    collected: &mut WatchedAssets,
) -> rusqlite::Result<()> {
    let mut previous_watchers = tx.prepare_cached(
        "SELECT DISTINCT asset_id FROM asset_watcher WHERE asset_id IN (
            SELECT asset_id FROM dag_schedule_asset_reference WHERE dag_id=?1
            UNION SELECT asset_id FROM task_outlet_asset_reference WHERE dag_id=?1
            UNION SELECT asset_id FROM task_inlet_asset_reference WHERE dag_id=?1)",
    )?;
    for id in previous_watchers.query_map([dag_id], |row| row.get::<_, i64>(0))? {
        collected.insert(id?);
    }
    Ok(())
}

fn store_asset(
    tx: &Transaction<'_>,
    now: &str,
    name: &str,
    uri: &str,
    group: &str,
    extra: &serde_json::Value,
) -> rusqlite::Result<i64> {
    let id = tx.query_row(r#"INSERT INTO asset(name,uri,"group",extra,created_at,updated_at)
                VALUES(?1,?2,?3,?4,?5,?5) ON CONFLICT(name,uri) DO UPDATE SET
                "group"=excluded."group",extra=excluded.extra,updated_at=excluded.updated_at RETURNING id"#,
                params![name,uri,group,extra.to_string(),now],|row|row.get(0))?;
    tx.execute(
        "INSERT INTO asset_active(name,uri) VALUES(?,?) ON CONFLICT DO NOTHING",
        [name, uri],
    )?;
    Ok(id)
}

fn store_alias(tx: &Transaction<'_>, name: &str, group: &str) -> rusqlite::Result<i64> {
    tx.query_row(r#"INSERT INTO asset_alias(name,"group") VALUES(?,?) ON CONFLICT(name) DO UPDATE SET "group"=excluded."group" RETURNING id"#,[name,group],|row|row.get(0))
}

fn sync_task_assets(
    tx: &Transaction<'_>,
    dag_id: &str,
    now: &str,
    dag: &serde_json::Value,
    collected: &mut WatchedAssets,
) -> Result<(), crate::dag_test::Error> {
    for task in dag["tasks"].as_array().into_iter().flatten() {
        let task = &task["__var"];
        let ports = if task["_is_mapped"] == true {
            &task["partial_kwargs"]
        } else {
            task
        };
        for field in ["inlets", "outlets"] {
            for item in ports[field].as_array().into_iter().flatten() {
                if !matches!(item["__type"].as_str(), Some("asset" | "asset_alias")) {
                    continue;
                }
                let asset = &item["__var"];
                let text = |value: &serde_json::Value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or(crate::dag_test::Error::Invalid("Invalid task asset"))
                };
                if item["__type"] == "asset_alias" {
                    store_alias(tx, &text(&asset["name"])?, &text(&asset["group"])?)?;
                    continue;
                }
                let id = store_asset(
                    tx,
                    now,
                    &text(&asset["name"])?,
                    &text(&asset["uri"])?,
                    &text(&asset["group"])?,
                    &asset["extra"],
                )?;
                collected.insert(id);
                let task_id = text(&task["task_id"])?;
                if field == "outlets" {
                    let ac = &asset["access_control"];
                    tx.execute("INSERT INTO task_outlet_asset_reference(asset_id,dag_id,task_id,allow_consumer_teams,allow_global_consumers,created_at,updated_at)
                    VALUES(?1,?2,?3,?4,?5,?6,?6) ON CONFLICT DO NOTHING",params![id,dag_id,task_id,ac["consumer_teams"].to_string(),ac["allow_global"].as_bool().unwrap_or(true),now])?;
                } else {
                    tx.execute("INSERT INTO task_inlet_asset_reference(asset_id,dag_id,task_id,created_at,updated_at)
                    VALUES(?1,?2,?3,?4,?4) ON CONFLICT DO NOTHING",params![id,dag_id,task_id,now])?;
                }
            }
        }
    }
    Ok(())
}

fn sync_watchers(
    tx: &Transaction<'_>,
    asset: i64,
    now: &str,
    cipher: Option<&fernet::MultiFernet>,
) -> Result<(), crate::dag_test::Error> {
    // A watcher belongs to the asset. A scan can cover just one of its DAGs.
    // Read only the latest definition of each referencing DAG, never historical versions.
    let mut declarations=tx.prepare(r#"
        WITH RECURSIVE owners AS (
            SELECT dag_id FROM dag_schedule_asset_reference WHERE asset_id=?1
            UNION SELECT dag_id FROM task_outlet_asset_reference WHERE asset_id=?1
            UNION SELECT dag_id FROM task_inlet_asset_reference WHERE asset_id=?1
        ), definitions AS (
            SELECT d.dag_id, dag_json(s.data,s.data_compressed)->'$.dag' AS dag FROM owners JOIN dag d USING(dag_id)
            JOIN serialized_dag s ON s.dag_version_id=(
                SELECT id FROM dag_version v WHERE v.dag_id=d.dag_id ORDER BY version_number DESC LIMIT 1
            ) WHERE NOT d.is_stale
        ), conditions(dag_id,node) AS (
            SELECT dag_id,dag->'$.timetable.__var.asset_condition' FROM definitions
            UNION ALL
            SELECT c.dag_id,j.value FROM conditions c,json_each(c.node,'$.objects') j
            WHERE c.node->>'$.__type' IN ('asset_all','asset_any')
        ), tasks AS (
            SELECT d.dag_id,coalesce(j.value->'$.__var.partial_kwargs',j.value->'$.__var') AS task
            FROM definitions d,json_each(d.dag,'$.tasks') j
        ), assets(dag_id,node) AS (
            SELECT dag_id,node FROM conditions WHERE node->>'$.__type'='asset'
            UNION ALL SELECT dag_id,j.value->'$.__var' FROM tasks,json_each(task,'$.inlets') j WHERE j.value->>'$.__type'='asset'
            UNION ALL SELECT dag_id,j.value->'$.__var' FROM tasks,json_each(task,'$.outlets') j WHERE j.value->>'$.__type'='asset'
        )
        SELECT w.value FROM assets x JOIN asset a ON a.id=?1
            AND a.name=x.node->>'$.name' AND a.uri=x.node->>'$.uri'
        JOIN asset_active active ON active.name=a.name AND active.uri=a.uri
        JOIN json_each(x.node,'$.watchers') w
        WHERE EXISTS(SELECT 1 FROM dag_schedule_asset_reference r JOIN dag d USING(dag_id)
            WHERE r.asset_id=?1 AND NOT d.is_paused AND NOT d.is_stale)
        ORDER BY x.dag_id,w.key"#)?;
    let mut keep = Vec::new();
    for row in declarations.query_map([asset], |r| r.get::<_, String>(0))? {
        let watcher: serde_json::Value = serde_json::from_str(&row?)
            .map_err(|_| crate::dag_test::Error::Invalid("Invalid watcher"))?;
        let trigger = &watcher["trigger"];
        let class = trigger["classpath"]
            .as_str()
            .ok_or(crate::dag_test::Error::Invalid("Missing trigger class"))?;
        let kwargs = &trigger["kwargs"];
        let queue = trigger["queue"].as_str();
        let mut existing=tx.prepare("SELECT DISTINCT t.id,t.kwargs FROM trigger t JOIN asset_watcher w ON t.id=w.trigger_id WHERE t.classpath=? AND t.queue IS ?")?;
        let mut matches = existing.query(params![class, queue])?;
        let mut id = None;
        while let Some(row) = matches.next()? {
            let text: String = row.get(1)?;
            let data = match cipher {
                Some(c) if !text.starts_with('{') => c.decrypt(&text).map_err(|_| {
                    crate::dag_test::Error::Invalid("Cannot decrypt watcher arguments")
                })?,
                _ => text.into_bytes(),
            };
            if serde_json::from_slice::<serde_json::Value>(&data)
                .ok()
                .as_ref()
                == Some(kwargs)
            {
                id = Some(row.get::<_, i64>(0)?);
                break;
            }
        }
        let id = if let Some(id) = id {
            id
        } else {
            let text = kwargs.to_string();
            let payload = cipher.map_or_else(|| text.clone(), |c| c.encrypt(text.as_bytes()));
            tx.query_row("INSERT INTO trigger(classpath,kwargs,queue,created_date) VALUES(?,?,?,?) RETURNING id",params![class,payload,queue,now],|r|r.get(0))?
        };
        tx.execute("INSERT INTO asset_watcher(asset_id,trigger_id,name) VALUES(?,?,?) ON CONFLICT(asset_id,trigger_id) DO UPDATE SET name=excluded.name",params![asset,id,watcher["name"].as_str()])?;
        keep.push(id);
    }
    tx.execute("DELETE FROM asset_watcher WHERE asset_id=? AND trigger_id NOT IN (SELECT value FROM json_each(?))",params![asset,serde_json::json!(keep).to_string()])?;
    Ok(())
}

fn sync_condition(
    tx: &Transaction<'_>,
    dag_id: &str,
    now: &str,
    condition: &crate::dag_schedule::Condition,
    collected: &mut WatchedAssets,
) -> Result<serde_json::Value, crate::dag_test::Error> {
    use crate::dag_schedule::Condition;
    use serde_json::json;
    match condition {
        Condition::AssetAlias { name, group } => {
            let id = store_alias(tx, name, group)?;
            tx.execute("INSERT INTO dag_schedule_asset_alias_reference(alias_id,dag_id,created_at,updated_at) VALUES(?1,?2,?3,?3) ON CONFLICT DO NOTHING",params![id,dag_id,now])?;
            Ok(json!({"alias":{"name":name,"group":group}}))
        }
        Condition::AssetRef { name, uri } => {
            let (field, value) = match (name, uri) {
                (Some(v), None) => ("name", v),
                (None, Some(v)) => ("uri", v),
                _ => return Err(crate::dag_test::Error::Invalid("Invalid asset reference")),
            };
            tx.execute(&format!("INSERT INTO dag_schedule_asset_{field}_reference({field},dag_id,created_at) VALUES(?,?,?) ON CONFLICT DO NOTHING"),[value.as_str(),dag_id,now])?;
            Ok(json!({"asset_ref":{(field):value}}))
        }
        Condition::Asset {
            name,
            uri,
            group,
            extra,
            access_control,
            ..
        } => {
            let id = store_asset(tx, now, name, uri, group, extra)?;
            tx.execute("INSERT INTO dag_schedule_asset_reference(asset_id,dag_id,allow_producer_teams,allow_global_producers,created_at,updated_at)
                VALUES(?1,?2,?3,?4,?5,?5) ON CONFLICT(asset_id,dag_id) DO UPDATE SET
                allow_producer_teams=excluded.allow_producer_teams,allow_global_producers=excluded.allow_global_producers,updated_at=excluded.updated_at",
                params![id,dag_id,access_control.get("producer_teams").unwrap_or(&json!([])).to_string(),access_control["allow_global"].as_bool().unwrap_or(true),now])?;
            collected.insert(id);
            Ok(json!({"asset":{"name":name,"uri":uri,"group":group,"id":id}}))
        }
        Condition::AssetAll { objects } | Condition::AssetAny { objects } => {
            let key = if matches!(condition, Condition::AssetAll { .. }) {
                "all"
            } else {
                "any"
            };
            let children = objects
                .iter()
                .map(|child| sync_condition(tx, dag_id, now, child, collected))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({(key): children}))
        }
    }
}

fn dag_warning(kind: &str) -> bool {
    if matches!(
        kind,
        "non-existent pool"
            | "task group cycle"
            | "runtime varying value"
            | "duplicate dag id"
            | "asset conflict"
    ) {
        return true;
    }
    let Some((namespace, code)) = kind.split_once(':') else {
        return false;
    };
    let valid = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_';
    kind.len() <= 50
        && namespace
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_lowercase)
        && namespace.bytes().all(valid)
        && !code.is_empty()
        && code.bytes().all(|c| valid(c) || matches!(c, b'.' | b'-'))
}

impl Snapshot {
    fn write(
        &mut self,
        tx: &Transaction<'_>,
        revision: &crate::local_dags::BundleVersion,
        compress: bool,
        hash: &impl Fn(String) -> Result<String, crate::dag_test::Error>,
        collected: &mut WatchedAssets,
    ) -> Result<(), crate::dag_test::Error> {
        let now: String =
            tx.query_row("SELECT strftime('%Y-%m-%d %H:%M:%f000','now')", [], |r| {
                r.get(0)
            })?;
        let payload: serde_json::Value = serde_json::from_str(&self.data)
            .map_err(|_| crate::dag_test::Error::Invalid("Invalid serialized DAG"))?;
        let dag = &payload["dag"];
        let schedule = crate::dag_schedule::Schedule::with_plugin(dag, self.custom.take())?;
        let previous=tx.query_row("SELECT data_interval_start,data_interval_end FROM dag_run
            WHERE dag_id=? AND run_type IN ('scheduled','backfill') AND data_interval_end IS NOT NULL
            ORDER BY logical_date DESC LIMIT 1",[&self.id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let (start, end) = schedule.next(dag, &now, previous)?.unzip();
        let (partition_key, partition_date) = if schedule.name == "CronPartitionTimetable" {
            end.as_deref()
                .map(|run| schedule.partition(&dag["timetable"]["__var"], run))
                .transpose()?
                .unzip()
        } else {
            (None, None)
        };
        let start = start.filter(|_| partition_key.is_none());
        let duplicate = tx
            .query_row(
                "SELECT relative_fileloc,bundle_name FROM dag WHERE dag_id=?1 AND is_stale=0
            AND (bundle_name IS NOT ?2 OR relative_fileloc IS NOT (?3->>'$.dag.relative_fileloc'))",
                params![self.id, self.bundle, self.data],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()?;
        tx.execute("INSERT INTO dag(dag_id,is_paused,is_stale,last_parsed_time,last_parse_duration,fileloc,relative_fileloc,bundle_name,bundle_version,owners,dag_display_name,
        description,timetable_type,timetable_summary,timetable_description,timetable_partitioned,timetable_periodic,
        timetable_asset_gated,partition_mapper_info,max_active_tasks,max_active_runs,max_consecutive_failed_dag_runs,
        has_task_concurrency_limits,has_import_errors,fail_fast,allowed_run_types,deadline,next_dagrun,next_dagrun_create_after,next_dagrun_data_interval_start,next_dagrun_data_interval_end,next_dagrun_partition_key,next_dagrun_partition_date)
        VALUES(?1,?2,0,?3,?18,?4->>'$.dag.fileloc',?4->>'$.dag.relative_fileloc',?4->>'$.dag.bundle_name',?12,?5,?4->>'$.dag.dag_display_name',
        ?4->>'$.dag.description',?6,?7,?8,?13,?9,?14,?15,
        ?4->>'$.dag.max_active_tasks',?4->>'$.dag.max_active_runs',?4->>'$.dag.max_consecutive_failed_dag_runs',
        EXISTS(SELECT 1 FROM json_each(?4,'$.dag.tasks') WHERE
            value->>'$.__var.max_active_tis_per_dag' IS NOT NULL OR value->>'$.__var.max_active_tis_per_dagrun' IS NOT NULL OR
            value->>'$.__var.partial_kwargs.max_active_tis_per_dag' IS NOT NULL OR value->>'$.__var.partial_kwargs.max_active_tis_per_dagrun' IS NOT NULL),
        0,coalesce(?4->>'$.dag.fail_fast',0),?4->'$.dag.allowed_run_types',?4->>'$.dag.deadline',?10,?11,?10,CASE WHEN ?16 IS NULL THEN ?11 END,?16,?17)
        ON CONFLICT(dag_id) DO UPDATE SET is_stale=0,last_parsed_time=excluded.last_parsed_time,
        fileloc=excluded.fileloc,relative_fileloc=excluded.relative_fileloc,bundle_name=excluded.bundle_name,
        bundle_version=excluded.bundle_version,owners=excluded.owners,description=excluded.description,dag_display_name=excluded.dag_display_name,
        asset_expression=NULL,deadline=excluded.deadline,last_parse_duration=excluded.last_parse_duration,timetable_type=excluded.timetable_type,
        timetable_summary=excluded.timetable_summary,timetable_description=excluded.timetable_description,
        timetable_partitioned=excluded.timetable_partitioned,timetable_periodic=excluded.timetable_periodic,timetable_asset_gated=excluded.timetable_asset_gated,partition_mapper_info=excluded.partition_mapper_info,
        max_active_tasks=excluded.max_active_tasks,max_active_runs=excluded.max_active_runs,
        max_consecutive_failed_dag_runs=excluded.max_consecutive_failed_dag_runs,has_task_concurrency_limits=excluded.has_task_concurrency_limits,
        has_import_errors=0,fail_fast=excluded.fail_fast,allowed_run_types=excluded.allowed_run_types,next_dagrun=excluded.next_dagrun,
        next_dagrun_create_after=excluded.next_dagrun_create_after,next_dagrun_data_interval_start=excluded.next_dagrun_data_interval_start,next_dagrun_data_interval_end=excluded.next_dagrun_data_interval_end,
        next_dagrun_partition_key=excluded.next_dagrun_partition_key,next_dagrun_partition_date=excluded.next_dagrun_partition_date",
        params![self.id,self.paused,now,self.data,self.owner,schedule.name,schedule.summary,schedule.description,schedule.periodic(),start,end,revision.version,schedule.partitioned,schedule.gated,schedule.mappers.to_string(),partition_key,partition_date,self.parse_duration])?;
        tx.execute(
            "DELETE FROM dag_warning WHERE dag_id=? AND warning_type!='asset conflict'",
            [&self.id],
        )?;
        let mut insert = tx.prepare("INSERT INTO dag_warning(dag_id,warning_type,message,timestamp) VALUES(?,?,?,?)
            ON CONFLICT(dag_id,warning_type) DO UPDATE SET message=excluded.message,timestamp=excluded.timestamp")?;
        for (kind, message) in &self.warnings {
            if dag_warning(kind) {
                insert.execute(params![self.id, kind, message, now])?;
            }
        }
        if let Some((path, bundle)) = duplicate {
            let message = format!(
                "Also registered from '{}' (bundle: '{}'), which is now overwritten by this file. See the FAQ on duplicate dag_id warnings for details.",
                path.as_deref().unwrap_or("None"),
                bundle.as_deref().unwrap_or("None")
            );
            insert.execute(params![self.id, "duplicate dag id", message, now])?;
        }
        collect_previous_watchers(tx, &self.id, collected)?;
        // Remove references from the previous definition, preserving historical events.
        for table in [
            "dag_schedule_asset_name_reference",
            "dag_schedule_asset_uri_reference",
            "dag_schedule_asset_alias_reference",
            "dag_schedule_asset_reference",
            "task_outlet_asset_reference",
            "task_inlet_asset_reference",
            "dag_owner_attributes",
            "dag_tag",
        ] {
            tx.execute(&format!("DELETE FROM {table} WHERE dag_id=?1"), [&self.id])?;
        }
        if let Some(condition) = &schedule.condition {
            let expression = sync_condition(tx, &self.id, &now, condition, collected)?;
            tx.execute(
                "UPDATE dag SET asset_expression=?1 WHERE dag_id=?2",
                params![expression.to_string(), self.id],
            )?;
        }
        sync_task_assets(tx, &self.id, &now, dag, collected)?;
        tx.execute(
            "INSERT INTO dag_tag(dag_id,name) SELECT ?1,value FROM json_each(?2,'$.dag.tags')",
            params![self.id, self.data],
        )?;
        tx.execute(
            "INSERT INTO dag_owner_attributes(dag_id,owner,link)
             SELECT ?1,key,value FROM json_each(?2,'$.dag.owner_links')",
            params![self.id, self.data],
        )?;
        let latest = tx
            .query_row(
                "SELECT v.id,v.version_number,s.dag_hash,v.bundle_name,dag_json(s.data,s.data_compressed),
            EXISTS(SELECT 1 FROM task_instance WHERE dag_id=v.dag_id AND dag_version_id=v.id)
            FROM dag_version v LEFT JOIN serialized_dag s ON s.dag_version_id=v.id
            WHERE v.dag_id=?1 ORDER BY v.version_number DESC LIMIT 1",
                [&self.id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, bool>(5)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()?;
        let alerts = dag["deadline"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut ids = Vec::new();
        let mut matched = Vec::new();
        if let Some((version, .., data)) = &latest
            && !alerts.is_empty()
        {
            let mut stmt=tx.prepare("SELECT j.value,a.reference,a.interval,a.callback_def FROM serialized_dag s,
                json_each(?2,'$.dag.deadline') j JOIN deadline_alert a ON a.serialized_dag_id=s.id AND a.id=replace(j.value,'-','')
                WHERE s.dag_version_id=?1 ORDER BY j.key")?;
            let mut rows = stmt.query(params![version, data])?;
            while let Some(row) = rows.next()? {
                let stored = ["reference", "interval", "callback"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, key)| {
                        let value = serde_json::from_str::<serde_json::Value>(
                            &row.get::<_, String>(i + 1)?,
                        )
                        .map_err(|_| {
                            crate::dag_test::Error::Invalid("Invalid stored deadline alert")
                        })?;
                        Ok((key, value))
                    })
                    .collect::<Result<Vec<_>, crate::dag_test::Error>>()?;
                // Reordering alerts and changing display names leave their identities intact.
                let Some(idx) = alerts.iter().enumerate().position(|(i, alert)| {
                    !matched.contains(&i) && stored.iter().all(|(key, value)| alert[*key] == *value)
                }) else {
                    ids.clear();
                    break;
                };
                matched.push(idx);
                ids.push(row.get::<_, String>(0)?);
            }
        }
        let mut reuse = ids.len() == alerts.len() && !ids.is_empty();
        let unchanged = loop {
            if !alerts.is_empty() {
                if !reuse {
                    ids = alerts.iter().map(|_| Uuid::now_v7().to_string()).collect();
                }
                let mut stored = payload.clone();
                stored["dag"]["deadline"] = serde_json::json!(ids);
                self.data = stored.to_string();
            }
            self.hash = hash(canonical(&self.data, false)?.to_string())?;
            // Equal hashes can hide a change in the order of mapped inputs or user values.
            let same = match &latest {
                Some((_, _, Some(old), bundle, _, Some(data)))
                    if old == &self.hash && bundle.as_ref() == Some(&self.bundle) =>
                {
                    canonical(data, true)? == canonical(&self.data, true)?
                }
                _ => false,
            };
            if reuse && !same && latest.as_ref().is_some_and(|v| v.4) {
                reuse = false;
                continue;
            }
            break same;
        };
        // Once a task instance references a version its serialized definition is historical.
        let version = match latest {
            Some((id, _, _, _, used, _)) if unchanged || !used => {
                tx.execute("UPDATE dag_version SET bundle_name=?3,bundle_version=?4,version_data=?5,last_updated=?2
                    WHERE id=?1 AND (bundle_name IS NOT ?3 OR bundle_version IS NOT ?4 OR version_data IS NOT ?5)",params![id,now,self.bundle,revision.version,revision.data])?;
                id
            }
            previous => {
                let id = key();
                let number = previous.map_or(1, |v| v.1 + 1);
                tx.execute("INSERT INTO dag_version(id,dag_id,version_number,bundle_name,created_at,last_updated,bundle_version,version_data)
                VALUES(?1,?2,?3,?5,?4,?4,?6,?7)",params![id,self.id,number,now,self.bundle,revision.version,revision.data])?;
                id
            }
        };
        // Airflow stores JSON null in the JSON column alongside the zlib BLOB.
        let compressed = (compress && !unchanged)
            .then(|| miniz_oxide::deflate::compress_to_vec_zlib(self.data.as_bytes(), 6));
        let data = if compressed.is_some() {
            "null"
        } else {
            &self.data
        };
        tx.execute("INSERT INTO serialized_dag(id,dag_id,dag_version_id,data,data_compressed,dag_hash,created_at,last_updated)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?7) ON CONFLICT(dag_version_id) DO UPDATE SET
        data=excluded.data,data_compressed=excluded.data_compressed,dag_hash=excluded.dag_hash,last_updated=excluded.last_updated
        WHERE NOT ?8",params![key(),self.id,version,data,compressed,self.hash,now,unchanged])?;
        if !reuse && !unchanged {
            tx.execute("DELETE FROM deadline_alert WHERE serialized_dag_id=(SELECT id FROM serialized_dag WHERE dag_version_id=?)",[&version])?;
        }
        for (i, id) in ids.iter().enumerate() {
            let alert = &alerts[if reuse { matched[i] } else { i }];
            let name = alert["name"].as_str();
            let id = id.replace('-', "");
            if reuse {
                tx.execute(
                    "UPDATE deadline_alert SET name=? WHERE id=? AND name IS NOT ?",
                    params![name, id, name],
                )?;
            } else {
                tx.execute("INSERT INTO deadline_alert(id,serialized_dag_id,created_at,name,reference,interval,callback_def)
                    SELECT ?1,id,?2,?3,?4,?5,?6 FROM serialized_dag WHERE dag_version_id=?7",
                    params![id,now,name,alert["reference"].to_string(),alert["interval"].to_string(),alert["callback"].to_string(),version])?;
            }
        }
        tx.execute("INSERT INTO dag_code(id,dag_id,dag_version_id,fileloc,source_code,source_code_hash,created_at,last_updated,language)
        VALUES(?1,?2,?3,?4->>'$.dag.fileloc',?5,?6,?7,?7,?8) ON CONFLICT(dag_version_id) DO UPDATE SET
        fileloc=excluded.fileloc,source_code=excluded.source_code,source_code_hash=excluded.source_code_hash,
        language=excluded.language,last_updated=excluded.last_updated
        WHERE source_code_hash!=excluded.source_code_hash OR fileloc!=excluded.fileloc OR language!=excluded.language",
        params![key(),self.id,version,self.data,self.source,self.source_hash,now,self.language])?;
        Ok(())
    }
}

pub(crate) struct Definition<'a> {
    pub tasks: Vec<&'a serde_json::Value>,
    pub mapped_members: std::collections::HashSet<String>,
    pub loop_members: std::collections::HashSet<String>,
    pub upstreams: std::collections::HashMap<String, Vec<String>>,
    pub leaves: std::collections::HashSet<String>,
}

// Restore definition edges before applying the scheduler's eligibility rules.
// Mapping inputs describe dependencies even before any concrete map index exists.
pub(crate) fn definition(dag: &serde_json::Value) -> Option<Definition<'_>> {
    let mut mapped_members = std::collections::HashSet::new();
    let mut loop_members = std::collections::HashSet::new();
    let tasks = grouped_tasks(dag, &mut mapped_members, &mut loop_members)?;
    let mut upstreams = std::collections::HashMap::new();
    let mut leaves = std::collections::HashSet::new();
    let mut edges = Vec::new();
    let mut references = Vec::new();
    for wrapper in &tasks {
        let task = &wrapper["__var"];
        let id = task["task_id"].as_str()?;
        if id.is_empty() || wrapper["__type"] != "operator" {
            return None;
        }
        upstreams.insert(id.to_owned(), Vec::new());
        let children: Vec<String> = task
            .get("downstream_task_ids")
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()
            .ok()?
            .unwrap_or_default();
        if children.is_empty() {
            leaves.insert(id.to_owned());
        }
        edges.push((id.to_owned(), children));
        if task["_is_mapped"] == true {
            let input = &task[task["_expand_input_attr"].as_str()?];
            references.extend(
                mapping_references(input)?
                    .into_iter()
                    .map(|parent| (id, parent)),
            );
        }
    }
    if crate::dag_graph::faulty_task(&edges).is_some() {
        return None;
    }
    for (parent, children) in edges {
        for child in children {
            upstreams.get_mut(&child)?.push(parent.clone());
        }
    }
    for (child, parent) in references {
        if !upstreams.get(child)?.iter().any(|id| id == parent) {
            return None;
        }
    }
    Some(Definition {
        tasks,
        mapped_members,
        loop_members,
        upstreams,
        leaves,
    })
}

pub(crate) fn xcom_sources(arg: &serde_json::Value) -> Option<Vec<&str>> {
    let mut references = Vec::new();
    let mut args = vec![arg];
    while let Some(arg) = args.pop() {
        match arg["type"].as_str() {
            Some("map") => args.push(&arg["arg"]),
            Some("zip" | "concat") => args.extend(arg["args"].as_array()?),
            None if arg["key"].is_string() => references.push(arg["task_id"].as_str()?),
            _ => return None,
        }
    }
    Some(references)
}

fn mapping_references(input: &serde_json::Value) -> Option<Vec<&str>> {
    use serde_json::Value;
    let mut references = Vec::new();
    let value = input.get("value")?;
    match input["type"].as_str()? {
        "dict-of-lists" if value["__type"] == "dict" && value["__var"].is_object() => (),
        "list-of-dicts"
            if value.is_array() || value["__type"] == "xcomref" || value["__type"] == "tuple" =>
        {
            ()
        }
        _ => return None,
    }
    let mut pending = vec![value];
    while let Some(item) = pending.pop() {
        match item {
            Value::Array(items) => pending.extend(items),
            Value::Object(_) if item["__type"] == "dict" => {
                pending.extend(item["__var"].as_object()?.values())
            }
            Value::Object(_) if item["__type"] == "tuple" => {
                pending.extend(item["__var"].as_array()?)
            }
            Value::Object(_) if item["__type"] == "xcomref" => {
                references.extend(xcom_sources(&item["__var"])?);
            }
            _ => (),
        }
    }
    Some(references)
}

fn grouped_tasks<'a>(
    dag: &'a serde_json::Value,
    mapped_members: &mut std::collections::HashSet<String>,
    loop_members: &mut std::collections::HashSet<String>,
) -> Option<Vec<&'a serde_json::Value>> {
    use std::collections::HashMap;

    let mut operators = HashMap::new();
    for wrapper in dag["tasks"].as_array()? {
        let id = wrapper["__var"]["task_id"].as_str()?;
        if operators.insert(id, wrapper).is_some() {
            return None;
        }
    }
    let mut tasks = Vec::with_capacity(operators.len());
    let mut groups = vec![(&dag["task_group"], false, None)];
    let mut terminals = std::collections::HashMap::new();
    let mut boundaries = Vec::new();
    let mut ids = std::collections::HashSet::new();
    let mut group_refs = Vec::new();
    while let Some((group, inherited_mapping, enclosing_loop)) = groups.pop() {
        let mapped = inherited_mapping || group["is_mapped"] == true;
        let mut current_loop = enclosing_loop;
        if (group["is_mapped"] == true) != group["expand_input"].is_object()
            || (group["is_mapped"] == true && group.get("loop").is_some())
        {
            return None;
        }
        if let Some(input) = group.get("expand_input") {
            boundaries.extend(mapping_references(input)?);
        }
        for side in ["upstream_task_ids", "downstream_task_ids"] {
            for task in group[side].as_array()? {
                boundaries.push(task.as_str()?);
            }
        }
        for side in ["upstream_group_ids", "downstream_group_ids"] {
            for id in group[side].as_array()? {
                group_refs.push(id.as_str()?);
            }
        }
        if let Some(spec) = group.get("loop") {
            if mapped || enclosing_loop.is_some() {
                return None;
            }
            spec["has_until"].as_bool()?;
            let gate = spec["gate_task_id"].as_str()?;
            let terminal = spec["terminal_task_id"].as_str()?;
            current_loop = Some(gate);
            terminals.insert(gate, terminal);
            if spec["max_iterations"].as_u64()? == 0
                || group["children"][gate][1] != gate
                || operators.get(gate)?["__var"]["task_type"] != "LoopGateOperator"
                || !operators.get(terminal)?["__var"]["downstream_task_ids"]
                    .as_array()?
                    .iter()
                    .any(|id| id == gate)
            {
                return None;
            }
        }
        for (key, child) in group["children"].as_object()? {
            let [kind, value] = child.as_array()?.as_slice() else {
                return None;
            };
            match kind.as_str()? {
                "operator" if value == key => {
                    let wrapper = operators.remove(key.as_str())?;
                    if mapped {
                        mapped_members.insert(key.clone());
                    }
                    if let Some(gate) = current_loop {
                        if terminals.get(gate) == Some(&key.as_str()) {
                            terminals.remove(gate);
                        }
                        loop_members.insert(key.clone());
                    }
                    tasks.push(wrapper);
                }
                "taskgroup" if ids.insert(key.as_str()) => {
                    groups.push((value, mapped, current_loop))
                }
                _ => return None,
            }
        }
    }
    if !terminals.is_empty()
        || !operators.is_empty()
        || group_refs.iter().any(|id| !ids.contains(id))
    {
        return None;
    }
    let task_ids = tasks
        .iter()
        .map(|t| t["__var"]["task_id"].as_str())
        .collect::<Option<std::collections::HashSet<_>>>()?;
    boundaries
        .iter()
        .all(|id| task_ids.contains(id))
        .then_some(tasks)
}

// Airflow v3 omits constructor defaults.
// Only strip equal values. Overrides must survive serialization and hashing.
pub(crate) fn compact(encoded: &str) -> Result<(String, String), crate::dag_test::Error> {
    use serde_json::{Value, json};
    let mut payload: Value = serde_json::from_str(encoded)
        .map_err(|_| crate::dag_test::Error::Invalid("Invalid serialized DAG"))?;
    let dag = &mut payload["dag"];
    definition(dag).ok_or(crate::dag_test::Error::Invalid("Invalid DAG task group"))?;
    for name in ["fail_fast", "render_template_as_native_obj"] {
        if dag[name] == false {
            dag.as_object_mut()
                .ok_or(crate::dag_test::Error::Invalid("Invalid DAG"))?
                .remove(name);
        }
    }
    let defaults = json!({
        "owner":"airflow","trigger_rule":"all_success","depends_on_past":false,
        "ignore_first_depends_on_past":false,"wait_for_past_depends_before_skipping":false,
        "wait_for_downstream":false,"retries":0,"queue":"default","pool":"default_pool",
        "pool_slots":1,"priority_weight":1,"weight_rule":"downstream","retry_exponential_backoff":0,
        "do_xcom_push":true,"returns_dag_result":false,"email_on_failure":true,"email_on_retry":true,
        "ui_color":"#fff","ui_fgcolor":"#000","template_ext":[],"template_fields_renderers":{},
        "downstream_task_ids":[],"allow_nested_operators":true,"multiple_outputs":false,
        "_is_sensor":false,"start_from_trigger":false,"is_setup":false,"is_teardown":false,"on_failure_fail_dagrun":false,
        "has_on_execute_callback":false,"has_on_failure_callback":false,"has_on_skipped_callback":false,
        "has_on_success_callback":false,"has_on_retry_callback":false
    });
    // Airflow indexes only owners present on the compact v3 operators.
    let mut owners = std::collections::BTreeSet::new();
    for task in dag["tasks"]
        .as_array_mut()
        .ok_or(crate::dag_test::Error::Invalid("Invalid DAG tasks"))?
    {
        compact_operator(&mut task["__var"], &defaults);
        if let Some(owner) = task["__var"]["owner"].as_str().filter(|s| !s.is_empty()) {
            owners.insert(owner);
        }
    }
    let owner = owners.into_iter().collect::<Vec<_>>().join(", ");
    Ok((payload.to_string(), owner))
}

fn compact_value(value: &mut serde_json::Value, defaults: &serde_json::Value) {
    if let Some(items) = value.as_array_mut() {
        for item in items {
            compact_value(item, defaults);
        }
        return;
    }
    match value["__type"].as_str() {
        Some("operator") => compact_operator(&mut value["__var"], defaults),
        Some("dict") => {
            if let Some(fields) = value["__var"].as_object_mut() {
                for item in fields.values_mut() {
                    compact_value(item, defaults);
                }
            }
        }
        Some("tuple" | "set") => compact_value(&mut value["__var"], defaults),
        _ => {}
    }
}

fn compact_operator(op: &mut serde_json::Value, defaults: &serde_json::Value) {
    use serde_json::{Value, json};
    for field in ["executor_config", "inlets", "outlets"] {
        if let Some(value) = op.get_mut(field) {
            compact_value(value, defaults);
        }
        if let Some(value) = op.get_mut("partial_kwargs").and_then(|p| p.get_mut(field)) {
            compact_value(value, defaults);
        }
    }
    if let Some(partial) = op.get_mut("partial_kwargs").and_then(Value::as_object_mut) {
        partial.retain(|key, value| defaults.get(key) != Some(value));
    }
    // The SDK's built-in @task adapter represents the standard Python provider on the wire.
    if op["task_type"] == "_PythonDecoratedOperator"
        && op["_task_module"] == "airflow.sdk.bases.decorator"
    {
        op["_task_module"] = json!("airflow.providers.standard.decorators.python");
    }
    let same_name = op["_operator_name"] == op["task_type"];
    if let Some(fields) = op.as_object_mut() {
        fields.retain(|key, value| {
            !(same_name && key == "_operator_name") && defaults.get(key) != Some(value)
        });
    }
}

// Airflow hashes the relative path, compares the bundle separately, and sorts
// metadata lists and tasks. Param values and mapping inputs are ordered data.
fn canonical(
    encoded: &str,
    preserve_inputs: bool,
) -> Result<serde_json::Value, crate::dag_test::Error> {
    use serde_json::Value;
    fn normalize(value: &mut Value, preserve_inputs: bool) {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    if preserve_inputs
                        && matches!(
                            key.as_str(),
                            "params"
                                | "executor_config"
                                | "start_trigger_args"
                                | "expand_input"
                                | "op_kwargs_expand_input"
                                | "partial_kwargs"
                        )
                    {
                        continue;
                    }
                    normalize(child, preserve_inputs);
                }
            }
            Value::Array(items) => {
                items.iter_mut().for_each(|v| normalize(v, preserve_inputs));
                if items.iter().all(Value::is_string) {
                    items.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
                } else if items.iter().all(|v| v["__var"]["task_id"].is_string()) {
                    items.sort_by(|a, b| {
                        a["__var"]["task_id"]
                            .as_str()
                            .cmp(&b["__var"]["task_id"].as_str())
                    });
                }
            }
            _ => {}
        }
    }
    let mut payload: Value = serde_json::from_str(encoded)
        .map_err(|_| crate::dag_test::Error::Invalid("Invalid serialized DAG"))?;
    if let Some(dag) = payload["dag"].as_object_mut() {
        dag.remove("fileloc");
        dag.remove("bundle_name");
    }
    normalize(&mut payload, preserve_inputs);
    Ok(payload)
}
