use percent_encoding::percent_decode_str;
use std::path::PathBuf;

pub(crate) fn file_path(url: &str) -> Option<PathBuf> {
    let (driver, rest) = url.split_once("://")?;
    if driver.split('+').next()? != "sqlite"
        || !driver
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '+'))
    {
        return None;
    }

    // The first slash separates the authority from the database. Keep any
    // further slashes, literal '+' and '#' and decode only after splitting.
    let (location, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (_, database) = location.split_once('/')?;
    let database = percent_decode_str(database).decode_utf8_lossy();
    if database.is_empty() || database == ":memory:" {
        return None;
    }

    // Repeated nonempty options were sequences, not scalar truth values.
    let mut uri = query.split('&').filter_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (!value.is_empty() && percent_decode_str(key).decode_utf8_lossy() == "uri")
            .then(|| percent_decode_str(value).decode_utf8_lossy())
    });
    if let Some(value) = uri.next()
        && uri.next().is_none()
        && matches!(
            value.to_ascii_lowercase().as_str(),
            "true" | "yes" | "on" | "1"
        )
    {
        return None;
    }
    Some(PathBuf::from(database.as_ref()))
}

pub(crate) struct Defaults {
    pub slots: i64,
    pub filename: String,
    pub elasticsearch_id: String,
    pub legacy_logs: bool,
}

impl Defaults {
    pub fn initialize_empty(&self, tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
        if tx.prepare("SELECT 1 FROM sqlite_schema")?.exists([])? {
            return Ok(());
        }
        tx.execute_batch(include_str!("airflow-3.4.0.sql"))?;
        tx.execute(
            "INSERT INTO slot_pool(pool, slots, description, include_deferred)
             VALUES ('default_pool', ?1, 'Default pool', 0)",
            [self.slots],
        )?;
        let insert = "INSERT INTO log_template(filename, elasticsearch_id, created_at)
                      VALUES (?1, ?2, strftime('%Y-%m-%d %H:%M:%f000','now'))";
        if self.legacy_logs {
            tx.execute(
                insert,
                [
                    "{{ ti.dag_id }}/{{ ti.task_id }}/{{ ts }}/{{ try_number }}.log",
                    "{dag_id}-{task_id}-{logical_date}-{try_number}",
                ],
            )?;
        }
        tx.execute(insert, [&self.filename, &self.elasticsearch_id])?;
        Ok(())
    }
}
