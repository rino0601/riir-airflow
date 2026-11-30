mod asgi_bridge;
mod cli;
mod executor;
mod http;
mod local_executor;
mod python;
mod scheduler;
mod state;

const HEALTH_BODY: &str = r#"{"status":"healthy"}"#;
