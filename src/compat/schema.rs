use crate::schema::{NonFinite, ParamFormats, Validator};
use pyo3::{exceptions::PyValueError, prelude::*};
use serde_json::Value;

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
                NonFinite::Nan(*id)
            }
            "Infinity" => NonFinite::Infinity,
            "-Infinity" => NonFinite::NegativeInfinity,
            _ => return Err(PyValueError::new_err(err.to_string())),
        };
        self.nonfinite = true;
        token
            .encode()
            .map_err(|err| PyValueError::new_err(err.to_string()))
    }
}

pub(super) fn provider_validator(schema: &Bound<'_, PyAny>) -> PyResult<Validator> {
    compile(schema, None, &mut Conversion::default())
}

fn compile(
    schema: &Bound<'_, PyAny>,
    formats: Option<ParamFormats>,
    conversion: &mut Conversion,
) -> PyResult<Validator> {
    let schema = conversion
        .json(schema)
        .map_err(|err| PyValueError::new_err(format!("Invalid JSON schema: {err}")))?;
    Validator::compile(&schema, conversion.nonfinite, formats).map_err(PyValueError::new_err)
}

pub(super) fn param_violation(
    schema: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<Option<String>> {
    let mut conversion = Conversion::default();
    let instance = conversion.json(value)?;
    let formats = ParamFormats {
        time: |s| {
            Python::attach(|py| {
                py.import("datetime")
                    .and_then(|m| {
                        m.getattr("datetime")?
                            .call_method1("strptime", (s, "%H:%M:%S"))
                    })
                    .is_ok()
            })
        },
        regex: |s| {
            Python::attach(|py| {
                py.import("re")
                    .and_then(|m| m.call_method1("compile", (s,)))
                    .is_ok()
            })
        },
    };
    let validator = compile(schema, Some(formats), &mut conversion)?;
    Ok(violation(&validator, &instance))
}

pub(super) fn provider_metadata(
    validator: &Validator,
    value: &Bound<'_, PyAny>,
) -> PyResult<Result<Value, String>> {
    let instance = Conversion::default().json(value)?;
    Ok(match violation(validator, &instance) {
        Some(message) => Err(message),
        None => Ok(instance),
    })
}

fn violation(validator: &Validator, instance: &Value) -> Option<String> {
    validator.violation(instance).map(|err| {
        format!(
            "{err} (schema {}, instance {})",
            err.schema_path(),
            err.instance_path()
        )
    })
}
