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
    AssetAll {
        objects: Vec<Condition>,
    },
    AssetAny {
        objects: Vec<Condition>,
    },
}

pub struct Schedule {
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
        let mut condition = None;
        let (frequency, summary, description) = match name {
            "AssetTriggeredTimetable" => {
                condition = Some(
                    serde_json::from_value(args["asset_condition"].clone()).map_err(|_| INVALID)?,
                );
                (
                    Frequency::Simple,
                    "Asset".into(),
                    "Triggered by assets".into(),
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
            "CronTriggerTimetable" | "CronDataIntervalTimetable" => {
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
        let lookback = args.get("interval").map(seconds).transpose()?;
        Ok(Self {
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

    pub fn manual(&self, logical: &str) -> Result<(String, String)> {
        let date = parse(logical)?;
        let (start, end) = if let Some(offset) = self.lookback {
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
        let (start, end, check) = match self.name.as_str() {
            "NullTimetable" | "AssetTriggeredTimetable" => return None,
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
                    if immediate.as_bool() == Some(true) || now - past <= buffer {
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
