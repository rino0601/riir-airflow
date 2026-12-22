//! Execution API PATCH bodies intercepted by the native supervisor.
//! Validate in place so omitted fields stay absent and explicit nulls survive.
use pyo3::{exceptions::PyValueError, prelude::*};
use serde_json::{Map, Value};
use speedate::{
    DateTime, DateTimeConfig, Duration, MicrosecondsPrecisionOverflowBehavior, TimeConfig,
    TimestampUnit,
};

type Object = Map<String, Value>;

#[derive(FromPyObject)]
pub(crate) enum Content {
    Text(String),
    Bytes(Vec<u8>),
}

impl Content {
    fn parse(self) -> PyResult<Object> {
        let bytes = match self {
            Self::Text(s) => s.into_bytes(),
            Self::Bytes(b) => b,
        };
        serde_json::from_slice(&bytes).map_err(|e| PyValueError::new_err(e.to_string()))
    }
}

fn invalid(field: &str) -> PyErr {
    PyValueError::new_err(format!("Invalid or missing task field: {field}"))
}

fn fields(body: &Object, allowed: &[&str]) -> PyResult<()> {
    for key in body.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(invalid(key));
        }
    }
    Ok(())
}

fn required<'a>(body: &'a Object, key: &str) -> PyResult<&'a str> {
    body.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(key))
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(b) => Some(u8::from(*b) as f64),
        Value::String(s) => s.trim().parse().ok(),
        _ => value.as_f64(),
    }
    .filter(|n| n.is_finite())
}

fn pid(value: &Value) -> PyResult<i64> {
    if let Some(n) = value.as_i64() {
        return Ok(n);
    }
    number(value)
        .filter(|n| n.fract() == 0. && n.abs() < i64::MAX as f64)
        .map(|n| n as i64)
        .ok_or_else(|| invalid("pid"))
}

fn config(unit: TimestampUnit) -> DateTimeConfig {
    DateTimeConfig {
        timestamp_unit: unit,
        time_config: TimeConfig::builder()
            .unix_timestamp_offset(Some(0))
            .microseconds_precision_overflow_behavior(
                MicrosecondsPrecisionOverflowBehavior::Truncate,
            )
            .build(),
    }
}

fn utc(body: &Object, key: &str) -> PyResult<DateTime> {
    let value = body.get(key).ok_or_else(|| invalid(key))?;
    let raw = value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string());
    DateTime::parse_str_with_config(&raw, &config(TimestampUnit::Infer))
        .and_then(|dt| dt.in_timezone(0))
        .ok()
        .filter(|dt| dt.date.year > 0)
        .ok_or_else(|| invalid(key))
}

fn sql(dt: DateTime) -> String {
    let t = dt.time;
    format!(
        "{} {:02}:{:02}:{:02}.{:06}",
        dt.date, t.hour, t.minute, t.second, t.microsecond
    )
}

fn retry_time(end: DateTime, delay: f64) -> PyResult<String> {
    let micros = i64::from(end.time.microsecond) + (delay.fract() * 1e6).round_ties_even() as i64;
    let seconds = end
        .timestamp()
        .checked_add(delay.trunc() as i64)
        .and_then(|s| s.checked_add(micros.div_euclid(1_000_000)))
        .ok_or_else(|| invalid("retry_delay_seconds"))?;
    DateTime::from_timestamp_with_config(
        seconds,
        micros.rem_euclid(1_000_000) as u32,
        &config(TimestampUnit::Second),
    )
    .map(sql)
    .map_err(|_| invalid("retry_delay_seconds"))
}

#[pyfunction]
pub(crate) fn startup_pid(content: Content) -> PyResult<i64> {
    let body = content.parse()?;
    fields(
        &body,
        &["state", "hostname", "unixname", "pid", "start_date"],
    )?;
    if required(&body, "state")? != "running" {
        return Err(invalid("state"));
    }
    required(&body, "hostname")?;
    required(&body, "unixname")?;
    utc(&body, "start_date")?;
    pid(body.get("pid").unwrap_or(&Value::Null))
}

fn check_success(body: &Object) -> PyResult<()> {
    if let Some(outlets) = body.get("task_outlets") {
        for outlet in outlets.as_array().ok_or_else(|| invalid("task_outlets"))? {
            let profile = outlet.as_object().ok_or_else(|| invalid("task_outlets"))?;
            fields(profile, &["type", "name", "uri"])?;
            required(profile, "type")?;
            for key in ["name", "uri"] {
                if !outlet[key].is_null() && !outlet[key].is_string() {
                    return Err(invalid(key));
                }
            }
        }
    }
    if let Some(events) = body.get("outlet_events") {
        if !events
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_object))
        {
            return Err(invalid("outlet_events"));
        }
    }
    Ok(())
}

fn check_loop(value: &mut Value) -> PyResult<()> {
    let decision = value
        .as_object_mut()
        .ok_or_else(|| invalid("loop_decision"))?;
    fields(decision, &["stop", "reason"])?;
    let stop = decision.get_mut("stop").ok_or_else(|| invalid("stop"))?;
    *stop = match stop.as_str().map(str::to_ascii_lowercase).as_deref() {
        Some("true" | "1" | "yes" | "on" | "t" | "y") => true,
        Some("false" | "0" | "no" | "off" | "f" | "n") => false,
        None if number(stop) == Some(1.) => true,
        None if number(stop) == Some(0.) => false,
        _ => return Err(invalid("stop")),
    }
    .into();
    if let Some(reason) = decision.get("reason").filter(|v| !v.is_null()) {
        if !reason
            .as_str()
            .is_some_and(|s| s.len() <= 512 && !s.contains('\0'))
        {
            return Err(invalid("reason"));
        }
    }
    Ok(())
}

#[pyfunction]
pub(crate) fn normalize_outcome(content: Content) -> PyResult<(String, Option<String>)> {
    let mut body = content.parse()?;
    let allowed: &[&str] = match required(&body, "state")? {
        "success" => {
            check_success(&body)?;
            &[
                "state",
                "end_date",
                "rendered_map_index",
                "loop_decision",
                "task_outlets",
                "outlet_events",
            ]
        }
        "failed" | "removed" | "skipped" | "upstream_failed" | "server_terminated" => &[
            "state",
            "end_date",
            "rendered_map_index",
            "loop_decision",
            "retry_reason",
            "hostname",
            "pid",
        ],
        "up_for_retry" => &[
            "state",
            "end_date",
            "rendered_map_index",
            "retry_reason",
            "retry_delay_seconds",
        ],
        "up_for_reschedule" => {
            let date = utc(&body, "reschedule_date")?;
            body.insert("reschedule_date".into(), date.to_string().into());
            &["state", "end_date", "reschedule_date"]
        }
        "deferred" => {
            required(&body, "classpath")?;
            required(&body, "next_method")?;
            &[
                "state",
                "classpath",
                "trigger_kwargs",
                "trigger_timeout",
                "queue",
                "next_method",
                "next_kwargs",
                "rendered_map_index",
            ]
        }
        "awaiting_input" => {
            required(&body, "next_method")?;
            &[
                "state",
                "timeout",
                "next_method",
                "next_kwargs",
                "rendered_map_index",
            ]
        }
        "scheduled" | "queued" | "restarting" => &["state"],
        _ => return Err(invalid("state")),
    };
    fields(&body, allowed)?;
    for (key, v) in &mut body {
        match key.as_str() {
            "next_kwargs" if !v.is_object() => return Err(invalid(key)),
            "trigger_kwargs" if !v.is_object() && !v.is_string() => return Err(invalid(key)),
            _ if v.is_null() => continue,
            "hostname" | "queue" | "retry_reason" | "rendered_map_index" if !v.is_string() => {
                return Err(invalid(key));
            }
            "pid" => *v = pid(v)?.into(),
            "loop_decision" => check_loop(v)?,
            "timeout" | "trigger_timeout" => {
                let duration = if let Some(raw) = v.as_str() {
                    Duration::parse_str(raw).map_err(|_| invalid(key))?
                } else {
                    let n = v
                        .as_f64()
                        .filter(|n| n.abs() < 86400. * 1e9)
                        .ok_or_else(|| invalid(key))?;
                    Duration::new(
                        n >= 0.,
                        (n.abs() / 86400.) as u32,
                        (n.abs() % 86400.) as u32,
                        (n.fract().abs() * 1e6).round() as u32,
                    )
                    .map_err(|_| invalid(key))?
                };
                *v = duration.to_string().into();
            }
            _ => (),
        }
    }
    let mut retry_at = None;
    if allowed.contains(&"end_date") {
        let end = utc(&body, "end_date")?;
        body.insert("end_date".into(), sql(end).into());
        if let Some(delay) = body.get_mut("retry_delay_seconds").filter(|v| !v.is_null()) {
            let seconds = number(delay).ok_or_else(|| invalid("retry_delay_seconds"))?;
            *delay = seconds.into();
            retry_at = Some(retry_time(end, seconds)?);
        }
    }
    let mut receipt = Value::Object(body);
    receipt.sort_all_objects();
    Ok((receipt.to_string(), retry_at))
}
