use pyo3::{exceptions::PyValueError, prelude::*};
use serde_json::Value;

// Python's JSON encoder accepts non-finite floats. Represent them only in the
// validation copy by non-integral decimals longer than any float repr. Neither
// Python integers nor finite floats can produce these tokens via json.dumps.
const NAN_PREFIX: &str = "0.100000000000000000000000000001";
const INF: &str = "0.100000000000000000000000000002";
const NEG_INF: &str = "-0.100000000000000000000000000002";

// A single conversion spans both Param schema and instance. Python's
// container equality recognizes repeated references to the same NaN.
#[derive(Default)]
struct Conversion {
    nan_ids: std::collections::HashMap<usize, usize>,
    nonfinite: bool,
}

impl Conversion {
    fn json(&mut self, value: &Bound<'_, PyAny>) -> PyResult<Value> {
        use pyo3::types::{PyDict, PyList, PyString, PyTuple};
        let dumps = value.py().import("json")?.getattr("dumps")?;
        let encoded = dumps.call1((value,))?;
        let text: &str = encoded.extract()?;
        let err = match serde_json::from_str(text) {
            Ok(v) => return Ok(v),
            Err(err) => err,
        };
        // Walk only containers rejected by serde_json. This keeps object
        // identity available without interpreting strings as numeric tokens.
        if let Ok(dict) = value.cast::<PyDict>() {
            let mut result = serde_json::Map::new();
            for (key, item) in dict.iter() {
                let name = if key.is_instance_of::<PyString>() {
                    key.extract::<String>()?
                } else {
                    dumps.call1((key,))?.extract::<String>()?
                };
                result.insert(name, self.json(&item)?);
            }
            return Ok(Value::Object(result));
        }
        if value.is_instance_of::<PyList>() || value.is_instance_of::<PyTuple>() {
            return value
                .try_iter()?
                .map(|item| self.json(&item?))
                .collect::<PyResult<_>>()
                .map(Value::Array);
        }
        let token = match text {
            "NaN" => {
                let next = self.nan_ids.len();
                let id = self.nan_ids.entry(value.as_ptr() as usize).or_insert(next);
                format!("{NAN_PREFIX}{id}1")
            }
            "Infinity" => INF.to_owned(),
            "-Infinity" => NEG_INF.to_owned(),
            _ => return Err(PyValueError::new_err(err.to_string())),
        };
        self.nonfinite = true;
        serde_json::from_str(&token).map_err(|err| PyValueError::new_err(err.to_string()))
    }
}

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

pub(super) fn provider_validator(schema: &Bound<'_, PyAny>) -> PyResult<jsonschema::Validator> {
    compile(schema, false, &mut Conversion::default())
}

fn compile(
    schema: &Bound<'_, PyAny>,
    formats: bool,
    conversion: &mut Conversion,
) -> PyResult<jsonschema::Validator> {
    let schema = conversion
        .json(schema)
        .map_err(|err| PyValueError::new_err(format!("Invalid JSON schema: {err}")))?;
    let mut options = jsonschema::options().should_validate_formats(formats);
    if conversion.nonfinite {
        let draft = jsonschema::Draft::default().detect(&schema);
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
                        "minimum" if parent.get("exclusiveMinimum") == Some(&Value::Bool(true)) => {
                            "exclusiveMinimum"
                        }
                        "maximum" if parent.get("exclusiveMaximum") == Some(&Value::Bool(true)) => {
                            "exclusiveMaximum"
                        }
                        _ => keyword,
                    }
                } else {
                    keyword
                };
                let finite = jsonschema::draft202012::new(&serde_json::json!({(keyword): limit}))?;
                Ok(Box::new(NumericRule {
                    keyword,
                    finite,
                    limit: nonfinite_number(limit),
                }))
            });
        }
    }
    if formats {
        // Param uses the same format checker for all schema drafts.
        let draft = jsonschema::Draft::default().detect(&schema);
        for name in ["uuid", "duration", "idn-hostname"] {
            if !options.is_known_format(draft, name) {
                let checker = jsonschema::draft202012::options()
                    .should_validate_formats(true)
                    .build(&serde_json::json!({"format": name}))
                    .map_err(|err| PyValueError::new_err(err.to_string()))?;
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
            .with_format("time", |s| {
                Python::attach(|py| {
                    py.import("datetime")
                        .and_then(|m| {
                            m.getattr("datetime")?
                                .call_method1("strptime", (s, "%H:%M:%S"))
                        })
                        .is_ok()
                })
            })
            .with_format("regex", |s| {
                Python::attach(|py| {
                    py.import("re")
                        .and_then(|m| m.call_method1("compile", (s,)))
                        .is_ok()
                })
            });
    }
    options
        .build(&schema)
        .map_err(|err| PyValueError::new_err(format!("Invalid JSON schema: {err}")))
}

pub(super) fn param_violation(
    schema: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<Option<String>> {
    let mut conversion = Conversion::default();
    let instance = conversion.json(value)?;
    let validator = compile(schema, true, &mut conversion)?;
    Ok(violation(&validator, &instance))
}

pub(super) fn provider_violation(
    validator: &jsonschema::Validator,
    value: &Bound<'_, PyAny>,
) -> PyResult<Option<String>> {
    Ok(violation(validator, &Conversion::default().json(value)?))
}

fn violation(validator: &jsonschema::Validator, instance: &Value) -> Option<String> {
    validator.validate(instance).err().map(|err| {
        format!(
            "{err} (schema {}, instance {})",
            err.schema_path(),
            err.instance_path()
        )
    })
}
