mod asgi_bridge;
mod cli;
mod executor;
mod http;
mod local_executor;
mod python;
mod scheduler;

const HEALTH_BODY: &str = r#"{"status":"healthy"}"#;
