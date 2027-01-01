//! Read the v3 timetable for bundle synchronization and DAG.test intervals.
use crate::dag_test::Error;
use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use serde_json::Value;

type Date = DateTime<Utc>;
type Result<T> = std::result::Result<T, Error>;
const INVALID: Error = Error::Invalid("invalid DAG timetable");
const FORMAT: &str = "%Y-%m-%d %H:%M:%S%.6f";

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

enum Zone {
    Named(Tz),
    Fixed(chrono::FixedOffset),
}

enum Frequency {
    Cron(Box<croner::Cron>, Zone),
    Delta(Duration),
    Calendar(chrono::Months),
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
        }
    }

    pub fn read(dag: &Value) -> Result<Self> {
        let timetable = &dag["timetable"];
        let name = timetable["__type"]
            .as_str()
            .ok_or(INVALID)?
            .rsplit('.')
            .next()
            .ok_or(INVALID)?;
        let args = &timetable["__var"];
        let condition = args
            .get("asset_condition")
            .map(|v| serde_json::from_value(v.clone()).map_err(|_| INVALID))
            .transpose()?;
        if matches!(name, "AssetOrTimeSchedule" | "AssetAndTimeSchedule") {
            let mut inner = Self::read(args)?;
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
                let dates = args["event_dates"].as_array().ok_or(INVALID)?;
                let summary = args["description"]
                    .as_str()
                    .map_or_else(|| format!("{} events", dates.len()), str::to_owned);
                let description = if let Some(text) = args["description"].as_str() {
                    text.to_owned()
                } else if dates.is_empty() {
                    "No events".into()
                } else {
                    format!(
                        "{} events between {} and {}",
                        dates.len(),
                        dates[0].as_str().ok_or(INVALID)?,
                        dates[dates.len() - 1].as_str().ok_or(INVALID)?
                    )
                };
                let mut events = dates
                    .iter()
                    .map(|v| {
                        DateTime::parse_from_rfc3339(v.as_str().ok_or(INVALID)?)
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
                let mut months = 0u32;
                let mut parts = Vec::new();
                let fields = args["delta"].as_object().ok_or(INVALID)?;
                for (key, scale) in [("years", 12), ("months", 1)] {
                    if let Some(value) = fields.get(key) {
                        let n = value
                            .as_u64()
                            .and_then(|v| u32::try_from(v).ok())
                            .ok_or(INVALID)?;
                        months = n
                            .checked_mul(scale)
                            .and_then(|m| months.checked_add(m))
                            .ok_or(INVALID)?;
                        parts.push(format!("{key}=+{n}"));
                    }
                }
                if months == 0 || parts.len() != fields.len() {
                    return Err(INVALID);
                }
                (
                    Frequency::Calendar(chrono::Months::new(months)),
                    format!("relativedelta({})", parts.join(", ")),
                    String::new(),
                )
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
        let lookback = if name == "CronPartitionTimetable" {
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
            Frequency::Calendar(months) if !inclusive => {
                if forward {
                    date.checked_add_months(*months)
                } else {
                    date.checked_sub_months(*months)
                }
            }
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
        } else if let Some(offset) = self.lookback {
            (date.checked_sub_signed(offset).ok_or(INVALID)?, date)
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
        Ok(self.next_interval(
            now,
            earliest,
            latest,
            previous,
            catchup,
            &dag["timetable"]["__var"]["run_immediately"],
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
                (end.checked_sub_signed(self.lookback?)?, end, end)
            }
            _ => {
                let mut start = match earliest {
                    Some(d) => Some(self.boundary(d, true, true)?),
                    None => None,
                };
                if !catchup {
                    let end = match self.frequency {
                        Frequency::Calendar(months) => {
                            // Month-end clamping carries into each subsequent boundary.
                            let mut end = earliest.unwrap_or(now);
                            while let Some(next) =
                                end.checked_add_months(months).filter(|next| *next <= now)
                            {
                                end = next;
                            }
                            end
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
