pub fn expand(expression: &str) -> &str {
    match expression {
        "@hourly" => "0 * * * *",
        "@daily" => "0 0 * * *",
        "@weekly" => "0 0 * * 0",
        "@monthly" => "0 0 1 * *",
        "@quarterly" => "0 0 1 */3 *",
        "@yearly" => "0 0 1 1 *",
        other => other,
    }
}

fn endpoint(index: usize, token: &str) -> Option<u16> {
    if let Ok(n) = token.parse() {
        return Some(if index == 4 && n == 7 { 0 } else { n });
    }
    let names = match index {
        2 if token.eq_ignore_ascii_case("L") => return Some(31),
        3 => "jan feb mar apr may jun jul aug sep oct nov dec",
        4 => "sun mon tue wed thu fri sat",
        _ => return None,
    };
    names
        .split_whitespace()
        .position(|name| token.eq_ignore_ascii_case(name))
        .map(|i| i as u16 + u16::from(index == 3))
}

// Convert Airflow's start/step shorthand to the bounded range croner expects.
fn component(index: usize, item: &str, draw: bool) -> Result<String, String> {
    const MAX: [u16; 7] = [59, 23, 31, 12, 6, 59, 2099];
    let (range, step) = item.split_once('/').unwrap_or((item, ""));
    // Validate the entire range. For execution choose one value or step origin.
    if range.eq_ignore_ascii_case("R") || range.starts_with("R(") || range.starts_with("r(") {
        let values = if range.len() == 1 {
            "*"
        } else {
            let bounds = range[2..].strip_suffix(')').ok_or("invalid random range")?;
            let (low, high) = bounds.split_once('-').ok_or("missing random range")?;
            if !matches!((low.parse::<u16>(), high.parse::<u16>()), (Ok(a), Ok(b)) if a < b) {
                return Err("invalid random range".into());
            }
            bounds
        };
        if draw {
            let (low, high) = if let Some((low, high)) = values.split_once('-') {
                (
                    low.parse::<u16>().map_err(|_| "invalid lower bound")?,
                    high.parse::<u16>().map_err(|_| "invalid upper bound")?,
                )
            } else {
                ([0, 0, 1, 1, 0, 0, 1970][index], MAX[index])
            };
            if step.is_empty() {
                return Ok(fastrand::u16(low..=high).to_string());
            }
            let stride = step
                .parse::<u16>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("invalid random step")?;
            let start = fastrand::u16(low..=high.min(low.saturating_add(stride - 1)));
            return Ok((start..=high)
                .step_by(stride.into())
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join(","));
        }
        return Ok(format!("{values}{}", &item[range.len()..]));
    }
    if index == 6
        && range != "*"
        && !range
            .split('-')
            .all(|n| n.parse::<u16>().is_ok_and(|y| (1970..=2099).contains(&y)))
    {
        return Err("cron year must be between 1970 and 2099".into());
    }
    if index == 4 {
        // The last Friday is L5 in Airflow and 5L in croner.
        if let Some(n) = item.strip_prefix(['L', 'l']) {
            if !n.parse::<u8>().is_ok_and(|n| n <= 7) {
                return Err("expected weekday number after L".into());
            }
            return Ok(format!("{n}L"));
        }
        if item.ends_with(['L', 'l']) {
            return Err("expected L before weekday number".into());
        }
    }
    if let Some((left, right)) = range.split_once('-')
        && let (Some(start), Some(end)) = (endpoint(index, left), endpoint(index, right))
    {
        let min = [0, 0, 1, 1, 0, 0, 1970][index];
        let max = MAX[index];
        if start > max || end > max || start < min || end < min {
            return Err("cron range out of bounds".into());
        }
        if start > end {
            let stride = if item.contains('/') {
                step.parse::<usize>()
                    .ok()
                    .filter(|v| *v > 0)
                    .ok_or("invalid cron step")?
            } else {
                1
            };
            return Ok((start..=max)
                .chain(min..=end)
                .step_by(stride)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(","));
        }
        return Ok(format!("{start}-{end}{}", &item[range.len()..]));
    }
    if !step.is_empty() && range != "*" && !range.contains('-') {
        return Ok(format!("{range}-{}/{step}", MAX[index]));
    }
    Ok(item.to_owned())
}

pub fn validate(expression: &str) -> Result<(), String> {
    normalize(expression, false).map(|_| ())
}

pub fn compile(expression: &str) -> Result<croner::Cron, String> {
    normalize(expression, true)
}

fn normalize(expression: &str, draw: bool) -> Result<croner::Cron, String> {
    let fields: Vec<_> = expression.split_whitespace().collect();
    if matches!(fields.len(), 5..=7) {
        let day = fields[4];
        let numbered = |item: &str| item.contains('#') || item.starts_with(['L', 'l']);
        if day.split(',').any(numbered) && !day.split(',').all(numbered) {
            return Err("cannot mix numbered and ordinary weekdays".into());
        }
        let mut normalized = Vec::new();
        for (index, field) in fields.iter().enumerate() {
            let items = field
                .split(',')
                .map(|item| component(index, item, draw))
                .collect::<Result<Vec<_>, _>>()?;
            normalized.push(items.join(","));
        }
        // Airflow places seconds after weekday, followed by an optional year.
        if fields.len() >= 6 {
            normalized[..6].rotate_right(1);
        }
        return parse(&normalized.join(" "));
    }
    parse(expression)
}

fn parse(expression: &str) -> Result<croner::Cron, String> {
    croner::parser::CronParser::new()
        .parse(expression)
        .map_err(|err| err.to_string())
}
