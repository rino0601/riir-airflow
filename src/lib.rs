mod cli;
mod compat;
mod dag_graph;
mod executor;
mod http;
mod process_title;
mod python;
mod scheduler;
mod sqlite;
mod task_payload;

const HEALTH_BODY: &str = r#"{"status":"healthy"}"#;
