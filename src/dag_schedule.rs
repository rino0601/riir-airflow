//! Read the v3 timetable for bundle synchronization and DAG.test intervals.
use crate::dag_test::Error;
use chrono::{DateTime, Datelike, Duration, Timelike, Utc};
use chrono_tz::Tz;
use serde_json::Value;

type Date = DateTime<Utc>;
type Result<T> = std::result::Result<T, Error>;
const INVALID: Error = Error::Invalid("invalid DAG timetable");
const FORMAT: &str = "%Y-%m-%d %H:%M:%S%.6f";

pub(crate) fn event_labels(
    dates: &[impl AsRef<str>],
    description: Option<&str>,
) -> (String, String) {
    if let Some(text) = description {
        return (text.to_owned(), text.to_owned());
    }
    let summary = format!("{} events", dates.len());
    let description = match (dates.first(), dates.last()) {
        (Some(first), Some(last)) => {
            format!("{summary} between {} and {}", first.as_ref(), last.as_ref())
        }
        _ => "No events".into(),
    };
    (summary, description)
}

fn parse(value: &str) -> Result<Date> {
    chrono::NaiveDateTime::parse_from_str(value, FORMAT)
        .map(|d| d.and_utc())
        .map_err(|_| INVALID)
}

fn seconds(v: &Value) -> Result<Duration> {
    Ok(Duration::microseconds(
        (v.as_f64().ok_or(INVALID)? * 1e6).round() as i64,
    ))
}

// Calendar fields replace components before the signed relative shift.
// Weekday selection is applied last, including when subtracting an interval.
struct Relative(Value);

impl Relative {
    fn summary(&self) -> Result<String> {
        let mut parts = Vec::new();
        for key in [
            "years",
            "months",
            "days",
            "leapdays",
            "hours",
            "minutes",
            "seconds",
            "microseconds",
            "year",
            "month",
            "day",
            "weekday",
            "hour",
            "minute",
            "second",
            "microsecond",
        ] {
            let Some(value) = self.0.get(key) else {
                continue;
            };
            let text = if key == "weekday" {
                let name = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
                    .get(value[0].as_u64().ok_or(INVALID)? as usize)
                    .ok_or(INVALID)?;
                if let Some(n) = value[1].as_i64() {
                    format!("{name}({n:+})")
                } else {
                    name.to_string()
                }
            } else if key.ends_with('s') {
                format!("{:+}", value.as_f64().ok_or(INVALID)?)
            } else {
                value.to_string()
            };
            parts.push(format!("{key}={text}"));
        }
        Ok(format!("relativedelta({})", parts.join(", ")))
    }

    fn duration(&self) -> Duration {
        let n = |key: &str| self.0[key].as_f64().unwrap_or_default();
        seconds(&Value::from(
            n("days") * 86400.
                + n("hours") * 3600.
                + n("minutes") * 60.
                + n("seconds")
                + n("microseconds") / 1e6,
        ))
        .unwrap_or_default()
    }

    fn shift(&self, date: Date, forward: bool) -> Option<Date> {
        let n = |key: &str| self.0[key].as_i64().unwrap_or_default();
        let field = |key: &str, default: u32| self.0[key].as_u64().map_or(default, |v| v as u32);
        let sign = if forward { 1 } else { -1 };
        let months = sign * (12 * n("years") + n("months"));
        let mut d = date
            .with_day(1)?
            .with_year(field("year", date.year() as u32) as i32)?
            .with_month(field("month", date.month()))?;
        let count = chrono::Months::new(months.unsigned_abs().try_into().ok()?);
        d = if months >= 0 {
            d.checked_add_months(count)?
        } else {
            d.checked_sub_months(count)?
        };
        let last = d
            .checked_add_months(chrono::Months::new(1))?
            .date_naive()
            .pred_opt()?
            .day();
        d = d
            .with_day(field("day", date.day()).min(last))?
            .with_hour(field("hour", date.hour()))?
            .with_minute(field("minute", date.minute()))?
            .with_second(field("second", date.second()))?
            .with_nanosecond(field("microsecond", date.nanosecond() / 1000) * 1000)?;
        if d.month() > 2 && d.date_naive().leap_year() {
            d = d.checked_add_signed(Duration::try_days(n("leapdays"))?)?;
        }
        d = d.checked_add_signed(if forward {
            self.duration()
        } else {
            -self.duration()
        })?;
        if let Some(day) = self.0["weekday"][0].as_i64() {
            let nth = self.0["weekday"][1].as_i64().unwrap_or(1);
            let diff = day - i64::from(d.weekday().num_days_from_monday());
            let jump = if nth < 0 {
                -(-diff).rem_euclid(7) + 7 * (nth + 1)
            } else {
                diff.rem_euclid(7) + 7 * (nth - 1)
            };
            d = d.checked_add_signed(Duration::try_days(jump)?)?;
        }
        Some(d)
    }
}

enum Zone {
    Named(Tz),
    Fixed(chrono::FixedOffset),
}

enum Frequency {
    Cron(Box<croner::Cron>, Zone),
    Delta(Duration),
    Calendar(Relative),
    Events(Vec<Date>, bool),
    Multiple(Vec<Schedule>),
    Simple,
    Plugin(bool),
}

#[derive(serde::Deserialize)]
#[serde(tag = "__type", rename_all = "snake_case")]
pub enum Condition {
    Asset {
        name: String,
        uri: String,
        group: String,
        extra: Value,
        #[serde(default)]
        access_control: Value,
    },
    AssetAlias {
        name: String,
        group: String,
    },
    AssetRef {
        name: Option<String>,
        uri: Option<String>,
    },
    AssetAll {
        objects: Vec<Condition>,
    },
    AssetAny {
        objects: Vec<Condition>,
    },
}

fn mapper_info(args: &Value) -> Value {
    fn keys<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
        match node["__type"].as_str() {
            Some("asset" | "asset_ref") => out.push(node),
            _ => {
                for child in node["objects"].as_array().into_iter().flatten() {
                    keys(child, out);
                }
            }
        }
    }
    let mut mapping = std::collections::HashMap::new();
    for pair in args["partition_mapper_config"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let mut assets = Vec::new();
        keys(&pair[0], &mut assets);
        for asset in assets {
            for key in ["name", "uri"] {
                if let Some(value) = asset[key].as_str() {
                    mapping.insert((key, value), &pair[1]);
                }
            }
        }
    }
    let mut assets = Vec::new();
    keys(&args["asset_condition"], &mut assets);
    assets.sort_by_key(|asset| asset["__type"] == "asset_ref");
    Value::Array(
        assets
            .into_iter()
            .map(|asset| {
                let mut entry = serde_json::json!({});
                let mut mapper = None;
                for key in ["name", "uri"] {
                    if let Some(value) = asset[key].as_str() {
                        entry[key] = value.into();
                        mapper = mapper.or_else(|| mapping.get(&(key, value)).copied());
                    }
                }
                entry["is_rollup"] = (mapper.unwrap_or(&args["default_partition_mapper"])["__type"]
                    == "airflow.partition_mappers.base.RollupMapper")
                    .into();
                entry
            })
            .collect(),
    )
}

pub struct Schedule {
    pub partitioned: bool,
    pub gated: bool,
    pub mappers: Value,
    pub condition: Option<Condition>,
    pub name: String,
    pub summary: String,
    pub description: String,
    frequency: Frequency,
    // Trigger timetables use an independent lookback, including zero.
    lookback: Option<Duration>,
    relative_interval: Option<Relative>,
}

impl Schedule {
    pub fn plugin(name: String, summary: String, description: String, periodic: bool) -> Self {
        Self {
            name,
            summary,
            description,
            frequency: Frequency::Plugin(periodic),
            partitioned: false,
            gated: false,
            mappers: serde_json::json!([]),
            condition: None,
            lookback: None,
            relative_interval: None,
        }
    }

    pub fn read(dag: &Value) -> Result<Self> {
        Self::with_plugin(dag, None)
    }

    pub fn with_plugin(dag: &Value, plugin: Option<Self>) -> Result<Self> {
        let timetable = &dag["timetable"];
        let name = timetable["__type"]
            .as_str()
            .ok_or(INVALID)?
            .rsplit('.')
            .next()
            .ok_or(INVALID)?;
        let args = &timetable["__var"];
        if !crate::scheduler::is_core_scheduling_class(timetable["__type"].as_str().ok_or(INVALID)?)
        {
            return plugin.ok_or(INVALID);
        }
        let condition = args
            .get("asset_condition")
            .map(|v| serde_json::from_value(v.clone()).map_err(|_| INVALID))
            .transpose()?;
        if matches!(name, "AssetOrTimeSchedule" | "AssetAndTimeSchedule") {
            let mut inner = Self::with_plugin(args, plugin)?;
            inner.partitioned = false;
            inner.mappers = serde_json::json!([]);
            inner.gated = name == "AssetAndTimeSchedule";
            let op = if inner.gated { "and" } else { "or" };
            inner.summary = format!("Asset {op} {}", inner.summary);
            inner.description = format!("Triggered by assets {op} {}", inner.description);
            inner.name = name.into();
            inner.condition = condition;
            return Ok(inner);
        }
        let (frequency, summary, description) = match name {
            "PartitionedAtRuntime" => (
                Frequency::Simple,
                name.into(),
                "Never, partition key(s) set at runtime".into(),
            ),
            "AssetTriggeredTimetable" | "PartitionedAssetTimetable" => (
                Frequency::Simple,
                if name == "PartitionedAssetTimetable" {
                    "Partitioned Asset"
                } else {
                    "Asset"
                }
                .into(),
                "Triggered by assets".into(),
            ),
            "EventsTimetable" => {
                let dates = args["event_dates"]
                    .as_array()
                    .ok_or(INVALID)?
                    .iter()
                    .map(|date| date.as_str().ok_or(INVALID))
                    .collect::<Result<Vec<_>>>()?;
                let (summary, description) =
                    match (args["_summary"].as_str(), args["description"].as_str()) {
                        (Some(summary), Some(description)) => {
                            (summary.to_owned(), description.to_owned())
                        }
                        _ => event_labels(&dates, args["description"].as_str()),
                    };
                let mut events = dates
                    .into_iter()
                    .map(|v| {
                        DateTime::parse_from_rfc3339(v)
                            .map(|date| date.to_utc())
                            .map_err(|_| INVALID)
                    })
                    .collect::<Result<Vec<_>>>()?;
                events.sort();
                (
                    Frequency::Events(events, args["restrict_to_events"] == true),
                    summary,
                    description,
                )
            }
            "MultipleCronTriggerTimetable" => {
                let expressions = args["expressions"]
                    .as_array()
                    .ok_or(INVALID)?
                    .iter()
                    .map(|v| v.as_str().ok_or(INVALID))
                    .collect::<Result<Vec<_>>>()?;
                let options = cronspeak::Options::new().time_format(cronspeak::TimeFormat::H24);
                let descriptions = expressions
                    .iter()
                    .map(|expr| cronspeak::describe_with(expr, &options).unwrap_or_default())
                    .collect::<Vec<_>>();
                let mut schedules = Vec::new();
                for expression in &expressions {
                    let mut single = timetable.clone();
                    single["__type"] = "airflow.timetables.trigger.CronTriggerTimetable".into();
                    single["__var"]["expression"] = (*expression).into();
                    schedules.push(Self::read(&serde_json::json!({"timetable":single}))?);
                }
                (
                    Frequency::Multiple(schedules),
                    expressions.join(", "),
                    descriptions.join(", "),
                )
            }
            "NullTimetable" => (
                Frequency::Simple,
                "None".into(),
                "Never, external triggers only".into(),
            ),
            "OnceTimetable" => (
                Frequency::Simple,
                "@once".into(),
                "Once, as soon as possible".into(),
            ),
            "ContinuousTimetable" => (
                Frequency::Simple,
                "@continuous".into(),
                "As frequently as possible, but only one run at a time.".into(),
            ),
            "CronPartitionTimetable" | "CronTriggerTimetable" | "CronDataIntervalTimetable" => {
                let expression = args["expression"].as_str().ok_or(INVALID)?;
                let zone = match &args["timezone"] {
                    Value::String(name) => Zone::Named(name.parse().map_err(|_| INVALID)?),
                    value => Zone::Fixed(
                        value
                            .as_i64()
                            .and_then(|n| i32::try_from(n).ok())
                            .and_then(chrono::FixedOffset::east_opt)
                            .ok_or(INVALID)?,
                    ),
                };
                let cron = crate::cron::compile(expression).map_err(Error::Unsupported)?;
                let options = cronspeak::Options::new().time_format(cronspeak::TimeFormat::H24);
                (
                    Frequency::Cron(Box::new(cron), zone),
                    expression.into(),
                    cronspeak::describe_with(expression, &options).unwrap_or_default(),
                )
            }
            "DeltaTriggerTimetable" | "DeltaDataIntervalTimetable" if args["delta"].is_object() => {
                let delta = Relative(args["delta"].clone());
                let summary = delta.summary()?;
                (Frequency::Calendar(delta), summary, String::new())
            }
            "DeltaTriggerTimetable" | "DeltaDataIntervalTimetable" => {
                let delta = seconds(&args["delta"])?;
                if delta <= Duration::zero() {
                    return Err(INVALID);
                }
                let days = delta.num_days();
                let mut text = match days {
                    0 => String::new(),
                    1 => "1 day, ".into(),
                    n => format!("{n} days, "),
                };
                text.push_str(&format!(
                    "{}:{:02}:{:02}",
                    delta.num_hours() % 24,
                    delta.num_minutes() % 60,
                    delta.num_seconds() % 60
                ));
                if delta.subsec_micros() != 0 {
                    text.push_str(&format!(".{:06}", delta.subsec_micros()));
                }
                (Frequency::Delta(delta), text, String::new())
            }
            _ => return Err(INVALID),
        };
        let lookback = if name == "CronPartitionTimetable" || args["interval"].is_object() {
            Some(Duration::zero())
        } else {
            args.get("interval").map(seconds).transpose()?
        };
        Ok(Self {
            partitioned: matches!(name, "CronPartitionTimetable" | "PartitionedAssetTimetable"),
            gated: false,
            mappers: if name == "PartitionedAssetTimetable" {
                mapper_info(args)
            } else {
                serde_json::json!([])
            },
            condition,
            name: name.into(),
            frequency,
            summary,
            description,
            lookback,
            relative_interval: args["interval"]
                .is_object()
                .then(|| Relative(args["interval"].clone())),
        })
    }

    pub fn periodic(&self) -> bool {
        match self.frequency {
            Frequency::Simple => false,
            Frequency::Plugin(periodic) => periodic,
            _ => true,
        }
    }

    fn boundary(&self, date: Date, forward: bool, inclusive: bool) -> Option<Date> {
        match &self.frequency {
            Frequency::Cron(cron, zone) => {
                fn at<T: chrono::TimeZone>(
                    cron: &croner::Cron,
                    local: DateTime<T>,
                    forward: bool,
                    inclusive: bool,
                ) -> Option<Date> {
                    let value = if forward {
                        cron.find_next_occurrence(&local, inclusive)
                    } else {
                        cron.find_previous_occurrence(&local, inclusive)
                    };
                    value.ok().map(|d| d.to_utc())
                }
                match zone {
                    Zone::Named(tz) => at(cron, date.with_timezone(tz), forward, inclusive),
                    Zone::Fixed(tz) => at(cron, date.with_timezone(tz), forward, inclusive),
                }
            }
            Frequency::Calendar(delta) if !inclusive => delta.shift(date, forward),
            Frequency::Delta(d) if !inclusive => {
                date.checked_add_signed(if forward { *d } else { -*d })
            }
            _ => Some(date),
        }
    }

    pub fn partition(&self, args: &Value, run: &str) -> Result<(String, String)> {
        let mut date = parse(run)?;
        let offset = args["run_offset"].as_i64().unwrap_or_default();
        for _ in 0..offset.unsigned_abs() {
            date = self.boundary(date, offset > 0, false).ok_or(INVALID)?;
        }
        let format = args["key_format"].as_str().ok_or(INVALID)?;
        if chrono::format::StrftimeItems::new(format)
            .any(|item| matches!(item, chrono::format::Item::Error))
        {
            return Err(INVALID);
        }
        let key = match &self.frequency {
            Frequency::Cron(_, Zone::Named(tz)) => {
                date.with_timezone(tz).format(format).to_string()
            }
            Frequency::Cron(_, Zone::Fixed(tz)) => {
                date.with_timezone(tz).format(format).to_string()
            }
            _ => return Err(INVALID),
        };
        Ok((key, date.format(FORMAT).to_string()))
    }

    fn interval_start(&self, date: Date) -> Option<Date> {
        if let Some(delta) = &self.relative_interval {
            delta.shift(date, false)
        } else {
            date.checked_sub_signed(self.lookback?)
        }
    }

    pub fn manual(&self, logical: &str) -> Result<(String, String)> {
        let date = parse(logical)?;
        let (start, end) = if let Frequency::Events(events, true) = &self.frequency {
            let event = events
                .iter()
                .rev()
                .find(|d| **d <= date)
                .or(events.first())
                .copied()
                .unwrap_or(date);
            (event, event)
        } else if self.lookback.is_some() {
            (self.interval_start(date).ok_or(INVALID)?, date)
        } else {
            let end = self.boundary(date, false, true).ok_or(INVALID)?;
            (self.boundary(end, false, false).ok_or(INVALID)?, end)
        };
        Ok((
            start.format(FORMAT).to_string(),
            end.format(FORMAT).to_string(),
        ))
    }

    pub fn next(
        &self,
        dag: &Value,
        now: &str,
        last: Option<(String, String)>,
    ) -> Result<Option<(String, String)>> {
        // A plugin's periodic flag is metadata, not a built-in recurrence rule.
        if matches!(self.frequency, Frequency::Plugin(_)) {
            return Ok(None);
        }
        let now = parse(now)?;
        let timestamp = |value: &Value| -> Result<Option<Date>> {
            if value.is_null() {
                return Ok(None);
            }
            Date::from_timestamp_micros(seconds(value)?.num_microseconds().ok_or(INVALID)?)
                .map(Some)
                .ok_or(INVALID)
        };
        let mut earliest = timestamp(&dag["start_date"])?;
        let mut latest = timestamp(&dag["end_date"])?;
        let mut task_end = None;
        let mut all_bounded = true;
        for task in dag["tasks"].as_array().ok_or(INVALID)? {
            let op = &task["__var"];
            if let Some(date) = timestamp(&op["start_date"])? {
                earliest = Some(date.min(earliest.unwrap_or(date)));
            }
            if let Some(date) = timestamp(&op["end_date"])?.or(timestamp(&dag["end_date"])?) {
                task_end = task_end.max(Some(date));
            } else {
                all_bounded = false;
            }
        }
        if all_bounded {
            latest = latest.max(task_end);
        }
        let previous = last
            .map(|(a, b)| -> Result<_> { Ok((parse(&a)?, parse(&b)?)) })
            .transpose()?;
        let catchup = dag["catchup"].as_bool().ok_or(INVALID)?;
        // A valid timetable may have no remaining occurrence. Keep the
        // definition and clear the next-run columns in that case.
        let mut args = &dag["timetable"]["__var"];
        if let Some(nested) = args.get("timetable") {
            args = &nested["__var"];
        }
        Ok(self.next_interval(
            now,
            earliest,
            latest,
            previous,
            catchup,
            &args["run_immediately"],
        ))
    }

    fn next_interval(
        &self,
        now: Date,
        earliest: Option<Date>,
        latest: Option<Date>,
        previous: Option<(Date, Date)>,
        catchup: bool,
        immediate: &Value,
    ) -> Option<(String, String)> {
        if let Frequency::Events(events, _) = &self.frequency {
            let event = events.iter().find(|d| {
                (catchup || **d >= now)
                    && earliest.is_none_or(|start| **d >= start)
                    && previous.is_none_or(|(_, end)| **d > end)
                    && latest.is_none_or(|end| **d <= end)
            })?;
            let text = event.format(FORMAT).to_string();
            return Some((text.clone(), text));
        }
        if let Frequency::Multiple(items) = &self.frequency {
            return items
                .iter()
                .filter_map(|schedule| {
                    schedule.next_interval(now, earliest, latest, previous, catchup, immediate)
                })
                .min();
        }
        let (start, end, check) = match self.name.as_str() {
            "NullTimetable"
            | "AssetTriggeredTimetable"
            | "PartitionedAssetTimetable"
            | "PartitionedAtRuntime" => return None,
            "OnceTimetable" if previous.is_some() => return None,
            "OnceTimetable" => {
                let date = earliest.unwrap_or(now);
                (date, date, date)
            }
            "ContinuousTimetable" => {
                let start = previous.map(|p| p.1).or(earliest).unwrap_or(now);
                (start, start.max(now), start.max(now))
            }
            _ if self.lookback.is_some() => {
                let mut end = if let Some((_, end)) = previous {
                    self.boundary(end, true, false)?
                } else if let Some(date) = earliest {
                    self.boundary(date, true, true)?
                } else {
                    let past = self.boundary(now, false, true)?;
                    let future = self.boundary(now, true, true)?;
                    let buffer = if immediate.is_number() {
                        seconds(immediate).ok()?
                    } else {
                        ((future - past) / 10).max(Duration::minutes(5))
                    };
                    if immediate.as_bool() == Some(true)
                        || (immediate != false && now - past <= buffer)
                    {
                        past
                    } else {
                        future
                    }
                };
                if !catchup {
                    end = end.max(self.boundary(now, false, true)?);
                    if let Some(date) = earliest {
                        end = end.max(self.boundary(date, true, true)?);
                    }
                }
                (self.interval_start(end)?, end, end)
            }
            _ => {
                let mut start = match earliest {
                    Some(d) => Some(self.boundary(d, true, true)?),
                    None => None,
                };
                if !catchup {
                    let end = match self.frequency {
                        Frequency::Calendar(ref delta) => {
                            if delta.0.get("years").is_none()
                                && delta.0.get("months").is_none()
                                && delta.duration() > Duration::zero()
                            {
                                let step = delta.duration().num_microseconds()?;
                                Date::from_timestamp_micros(
                                    now.timestamp_micros().div_euclid(step) * step,
                                )?
                            } else {
                                // Month-end clamping carries into each subsequent boundary.
                                let mut end = earliest.unwrap_or(now);
                                while let Some(next) = delta
                                    .shift(end, true)
                                    .filter(|next| *next > end && *next <= now)
                                {
                                    end = next;
                                }
                                end
                            }
                        }
                        Frequency::Delta(d) => {
                            let step = d.num_microseconds()?;
                            Date::from_timestamp_micros(
                                now.timestamp_micros().div_euclid(step) * step,
                            )?
                        }
                        _ => self.boundary(now, false, true)?,
                    };
                    start = start.max(Some(self.boundary(end, false, false)?));
                }
                if let Some((old, end)) = previous {
                    start = start.max(Some(self.boundary(end, false, true)?));
                    if start <= Some(old) {
                        start = Some(self.boundary(old, true, false)?);
                    }
                }
                let start = start?;
                (start, self.boundary(start, true, false)?, start)
            }
        };
        if latest.is_some_and(|date| check > date) {
            return None;
        }
        Some((
            start.format(FORMAT).to_string(),
            end.format(FORMAT).to_string(),
        ))
    }
}
