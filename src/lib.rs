mod cli;
mod compat;
mod configuration;
mod dag_graph;
mod dag_test;
mod executor;
mod http;
mod local_dags;
mod process_title;
mod provider_runtime;
mod providers_discovery;
mod python;
mod scheduler;
mod schema;
mod sqlite;
mod task_payload;
mod xcom;

const HEALTH_BODY: &str = r#"{"status":"healthy"}"#;
