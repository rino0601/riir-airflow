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

pub fn validate(expression: &str) -> Result<(), String> {
    // Airflow accepts seconds after weekday, followed by an optional year.
    let mut fields: Vec<_> = expression.split_whitespace().collect();
    if matches!(fields.len(), 6 | 7) {
        fields[..6].rotate_right(1);
    }
    croner::parser::CronParser::new()
        .parse(&fields.join(" "))
        .map(|_| ())
        .map_err(|err| err.to_string())
}
