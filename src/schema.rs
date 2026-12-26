use serde_json::Value;

// Python's JSON encoder accepts non-finite floats. Represent them only in the
// validation copy by non-integral decimals longer than any float repr. Neither
// Python integers nor finite floats can produce these tokens via json.dumps.
const NAN_PREFIX: &str = "0.100000000000000000000000000001";
const INF: &str = "0.100000000000000000000000000002";
const NEG_INF: &str = "-0.100000000000000000000000000002";

// Only the ordering relative to infinities matters here. The crate handles
// comparisons between finite numbers at their original precision.
fn nonfinite_number(value: &Value) -> Option<f64> {
    match value.as_number()?.as_str() {
        text if text.starts_with(NAN_PREFIX) => Some(f64::NAN),
        INF => Some(f64::INFINITY),
        NEG_INF => Some(f64::NEG_INFINITY),
        _ => None,
    }
}

struct NumericRule {
    limit: Option<f64>,
    keyword: &'static str,
    finite: jsonschema::Validator,
}

impl<'i> jsonschema::Keyword<'i> for NumericRule {
    fn is_valid(&self, instance: &'i Value) -> bool {
        if !instance.is_number() {
            return true;
        }
        let number = nonfinite_number(instance);
        if number.is_none() && self.limit.is_none() {
            return self.finite.is_valid(instance);
        }
        if self.keyword == "multipleOf" {
            return number.is_none() && self.limit == Some(f64::INFINITY);
        }
        use std::cmp::Ordering::{Equal, Greater, Less};
        let order = number
            .unwrap_or_default()
            .partial_cmp(&self.limit.unwrap_or_default());
        // Unordered comparisons with NaN do not violate Python bounds.
        match self.keyword {
            "minimum" => order != Some(Less),
            "maximum" => order != Some(Greater),
            "exclusiveMinimum" => !matches!(order, Some(Less | Equal)),
            "exclusiveMaximum" => !matches!(order, Some(Greater | Equal)),
            _ => unreachable!(),
        }
    }

    fn validate(&self, instance: &'i Value) -> Result<(), jsonschema::ValidationError<'i>> {
        if self.is_valid(instance) {
            Ok(())
        } else {
            Err(jsonschema::ValidationError::custom(format!(
                "failed {}",
                self.keyword
            )))
        }
    }
}

pub(crate) enum NonFinite {
    Nan(usize),
    Infinity,
    NegativeInfinity,
}
impl NonFinite {
    pub(crate) fn encode(self) -> serde_json::Result<Value> {
        match self {
            Self::Nan(id) => serde_json::from_str(&format!("{NAN_PREFIX}{id}1")),
            Self::Infinity => serde_json::from_str(INF),
            Self::NegativeInfinity => serde_json::from_str(NEG_INF),
        }
    }
}
pub(crate) struct ParamFormats {
    pub time: fn(&str) -> bool,
    pub regex: fn(&str) -> bool,
}
pub(crate) struct Validator(jsonschema::Validator);
impl Validator {
    pub(crate) fn violation<'i>(
        &self,
        instance: &'i Value,
    ) -> Option<jsonschema::ValidationError<'i>> {
        self.0.validate(instance).err()
    }
    pub(crate) fn compile(
        schema: &Value,
        nonfinite: bool,
        formats: Option<ParamFormats>,
    ) -> Result<Self, String> {
        let draft = jsonschema::Draft::default().detect(schema);
        let mut options = jsonschema::options().should_validate_formats(formats.is_some());
        if nonfinite {
            for keyword in [
                "minimum",
                "maximum",
                "exclusiveMinimum",
                "exclusiveMaximum",
                "multipleOf",
            ] {
                if draft == jsonschema::Draft::Draft4 && keyword.starts_with("exclusive") {
                    continue;
                }
                options = options.with_keyword(keyword, move |parent, limit, _| {
                    // Draft 4 expresses exclusivity as a boolean sibling.
                    let keyword = if draft == jsonschema::Draft::Draft4 {
                        match keyword {
                            "minimum"
                                if parent.get("exclusiveMinimum") == Some(&Value::Bool(true)) =>
                            {
                                "exclusiveMinimum"
                            }
                            "maximum"
                                if parent.get("exclusiveMaximum") == Some(&Value::Bool(true)) =>
                            {
                                "exclusiveMaximum"
                            }
                            _ => keyword,
                        }
                    } else {
                        keyword
                    };
                    let finite =
                        jsonschema::draft202012::new(&serde_json::json!({(keyword): limit}))?;
                    Ok(Box::new(NumericRule {
                        keyword,
                        finite,
                        limit: nonfinite_number(limit),
                    }))
                });
            }
        }
        if let Some(formats) = formats {
            // Param uses the same format checker for all schema drafts.
            for name in ["uuid", "duration", "idn-hostname"] {
                if !options.is_known_format(draft, name) {
                    let checker = jsonschema::draft202012::options()
                        .should_validate_formats(true)
                        .build(&serde_json::json!({"format": name}))
                        .map_err(|err| err.to_string())?;
                    options = options.with_format(name, move |s| checker.is_valid(&Value::from(s)));
                }
            }
            // Optional checkers absent in Airflow's environment remain annotations.
            for name in [
                "date-time",
                "hostname",
                "iri",
                "iri-reference",
                "json-pointer",
                "relative-json-pointer",
                "uri",
                "uri-reference",
                "uri-template",
            ] {
                options = options.with_format(name, |_| true);
            }
            for name in ["email", "idn-email"] {
                options = options.with_format(name, |s| s.contains('@'));
            }
            options = options
                .with_format("time", formats.time)
                .with_format("regex", formats.regex);
        }
        options
            .build(schema)
            .map(Self)
            .map_err(|err| format!("Invalid JSON schema: {err}"))
    }
}
