use pyo3::exceptions::{
    PyAttributeError, PyException, PyImportError, PyNotImplementedError, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PyString, PyTuple};
use std::ffi::CStr;

pub const MODULE_PATH: &str = "airflow.sdk.definitions.retry_policy";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

type Object<'py> = Bound<'py, PyAny>;

fn action<'py>(py: Python<'py>, name: &str) -> PyResult<Object<'py>> {
    module(py)?.getattr("RetryAction")?.getattr(name)
}

#[pyfunction(name = "_validate_bounds")]
fn validate_bounds(instance: &Object<'_>) -> PyResult<()> {
    let py = instance.py();
    let selected = instance.getattr("action")?;
    let count = instance.getattr("max_reschedules")?;
    let timeout = instance.getattr("reschedule_timeout")?;
    if !selected.is(action(py, "RESCHEDULE")?) {
        if !count.is_none() || !timeout.is_none() {
            return Err(PyValueError::new_err(format!(
                "max_reschedules and reschedule_timeout only apply to RetryAction.RESCHEDULE, not {}.",
                selected.str()?
            )));
        }
        return Ok(());
    }
    if count.is_none() && timeout.is_none() {
        return Err(PyValueError::new_err(
            "RetryAction.RESCHEDULE needs max_reschedules, reschedule_timeout, or both.",
        ));
    }
    if !count.is_none() && count.lt(1)? {
        return Err(PyValueError::new_err(format!(
            "max_reschedules must be at least 1, got {}.",
            count.str()?
        )));
    }
    if !timeout.is_none()
        && timeout.le(py.import("datetime")?.getattr("timedelta")?.call1((0,))?)?
    {
        return Err(PyValueError::new_err(format!(
            "reschedule_timeout must be positive, got {}.",
            timeout.str()?
        )));
    }
    Ok(())
}

fn specs<'py>(rule: &Object<'py>) -> PyResult<Bound<'py, PyList>> {
    let exception = rule.getattr("exception")?;
    if let Ok(list) = exception.cast::<PyList>() {
        return Ok(list.clone());
    }
    PyList::new(rule.py(), [exception])
}

fn log<'py>(py: Python<'py>) -> PyResult<Object<'py>> {
    module(py)?.getattr("log")
}

fn import_spec<'py>(spec: &Object<'py>, warning: &str) -> PyResult<Option<Object<'py>>> {
    let py = spec.py();
    let import_string = py
        .import("airflow.sdk.module_loading")?
        .getattr("import_string")?;
    match import_string.call1((spec,)) {
        Ok(resolved) => Ok(Some(resolved)),
        Err(error)
            if error.is_instance_of::<PyImportError>(py)
                || error.is_instance_of::<PyAttributeError>(py) =>
        {
            log(py)?.call_method1("warning", (warning, spec))?;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[pyfunction(name = "_init_rule")]
fn init_rule(rule: &Object<'_>) -> PyResult<()> {
    validate_bounds(rule)?;
    for spec in specs(rule)?.as_any().try_iter()? {
        let spec = spec?;
        if spec.is_instance_of::<PyString>() {
            if !spec.is_truthy()? || !spec.contains(".")? {
                return Err(PyValueError::new_err(format!(
                    "RetryRule exception string must be a dotted import path (e.g. 'builtins.ValueError'), got {}",
                    spec.repr()?
                )));
            }
            import_spec(
                &spec,
                "RetryRule: exception class %r could not be imported at parse time. It may resolve on the worker, but check for typos.",
            )?;
        }
    }
    Ok(())
}

fn paths<'py>(rule: &Object<'py>) -> PyResult<Bound<'py, PyList>> {
    let paths = PyList::empty(rule.py());
    for spec in specs(rule)?.as_any().try_iter()? {
        let spec = spec?;
        if spec.is_instance_of::<PyString>() {
            paths.append(spec)?;
        } else {
            paths.append(format!(
                "{}.{}",
                spec.getattr("__module__")?.str()?,
                spec.getattr("__qualname__")?.str()?
            ))?;
        }
    }
    Ok(paths)
}

#[pyfunction(name = "_exception_path")]
fn exception_path<'py>(rule: &Object<'py>) -> PyResult<Object<'py>> {
    let paths = paths(rule)?;
    if paths.len() == 1 {
        return paths.get_item(0);
    }
    PyString::new(rule.py(), ",").call_method1("join", (paths,))
}

#[pyfunction(name = "_matches")]
fn matches(rule: &Object<'_>, exc: &Object<'_>) -> PyResult<bool> {
    let py = rule.py();
    let cached = rule.getattr("_resolved_classes")?;
    let resolved = if cached.is(py.get_type::<PyAny>()) {
        let classes = PyList::empty(py);
        for spec in specs(rule)?.as_any().try_iter()? {
            let spec = spec?;
            if spec.is_instance_of::<pyo3::types::PyType>() {
                classes.append(spec)?;
            } else if let Some(class) = import_spec(
                &spec,
                "Could not import exception class %r, it will not match",
            )? {
                classes.append(class)?;
            }
        }
        if classes.is_empty() {
            rule.setattr("_resolved_classes", py.None())?;
        } else {
            rule.setattr("_resolved_classes", &classes)?;
        }
        classes.into_any()
    } else {
        cached
    };
    if !resolved.is_truthy()? {
        return Ok(false);
    }
    if rule.getattr("match_subclasses")?.is_truthy()? {
        let classes = py.get_type::<PyTuple>().call1((resolved,))?;
        exc.is_instance(&classes)
    } else {
        resolved.contains(exc.get_type())
    }
}

#[pyfunction(name = "_serialize_rule")]
fn serialize_rule<'py>(rule: &Object<'py>) -> PyResult<Bound<'py, PyDict>> {
    let paths = paths(rule)?;
    let result = PyDict::new(rule.py());
    let exception = if paths.len() > 1 {
        paths.into_any()
    } else {
        paths.get_item(0)?
    };
    result.set_item("exception", exception)?;
    result.set_item("action", rule.getattr("action")?.getattr("value")?)?;
    result.set_item("match_subclasses", rule.getattr("match_subclasses")?)?;
    for field in [
        "retry_delay",
        "reason",
        "max_reschedules",
        "reschedule_timeout",
    ] {
        let mut value = rule.getattr(field)?;
        if !value.is_none() {
            if matches!(field, "retry_delay" | "reschedule_timeout") {
                value = value.call_method0("total_seconds")?;
            }
            result.set_item(field, value)?;
        }
    }
    Ok(result)
}

#[pyfunction(name = "_deserialize_rule")]
fn deserialize_rule<'py>(cls: &Object<'py>, data: &Object<'py>) -> PyResult<Object<'py>> {
    let py = cls.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("exception", data.get_item("exception")?)?;
    kwargs.set_item(
        "action",
        module(py)?
            .getattr("RetryAction")?
            .call1((data.get_item("action")?,))?,
    )?;
    for field in [
        "retry_delay",
        "reason",
        "match_subclasses",
        "max_reschedules",
        "reschedule_timeout",
    ] {
        let value = match field {
            "retry_delay" | "reschedule_timeout" if data.contains(field)? => {
                let seconds = PyDict::new(py);
                seconds.set_item("seconds", data.get_item(field)?)?;
                py.import("datetime")?
                    .getattr("timedelta")?
                    .call((), Some(&seconds))?
            }
            "retry_delay" | "reschedule_timeout" => py.None().into_bound(py),
            "match_subclasses" => data.call_method1("get", (field, true))?,
            _ => data.call_method1("get", (field,))?,
        };
        kwargs.set_item(field, value)?;
    }
    cls.call((), Some(&kwargs))
}

#[pyfunction(name = "_unsupported_serialize")]
fn unsupported_serialize(policy: &Object<'_>) -> PyResult<()> {
    Err(PyNotImplementedError::new_err(format!(
        "{} must implement serialize()",
        type_name(policy)?
    )))
}

fn type_name<'py>(value: &Object<'py>) -> PyResult<Object<'py>> {
    value.get_type().getattr("__name__")
}

#[pyfunction(name = "_init_exception_policy")]
fn init_exception_policy(
    policy: &Object<'_>,
    rules: &Object<'_>,
    default: &Object<'_>,
) -> PyResult<()> {
    if default.is(action(policy.py(), "RESCHEDULE")?) {
        return Err(PyValueError::new_err(
            "ExceptionRetryPolicy default cannot be RESCHEDULE, which needs bounds; use a RetryRule with max_reschedules or reschedule_timeout instead.",
        ));
    }
    policy.setattr("rules", rules)?;
    policy.setattr("default", default)
}

#[pyfunction(name = "_evaluate_exception_policy")]
fn evaluate_exception_policy<'py>(
    policy: &Object<'py>,
    exception: &Object<'py>,
) -> PyResult<Object<'py>> {
    let py = policy.py();
    let decision = module(py)?.getattr("RetryDecision")?;
    for rule in policy.getattr("rules")?.try_iter()? {
        let rule = rule?;
        if rule.call_method1("matches", (exception,))?.is_truthy()? {
            let kwargs = PyDict::new(py);
            for field in [
                "action",
                "retry_delay",
                "reason",
                "max_reschedules",
                "reschedule_timeout",
            ] {
                let value = rule.getattr(field)?;
                if field == "reason" && !value.is_truthy()? {
                    kwargs
                        .set_item(field, format!("Matched rule for {}", type_name(exception)?))?;
                } else {
                    kwargs.set_item(field, value)?;
                }
            }
            return decision.call((), Some(&kwargs));
        }
    }
    decision.call1((policy.getattr("default")?,))
}

#[pyfunction(name = "_serialize_exception_policy")]
fn serialize_exception_policy<'py>(policy: &Object<'py>) -> PyResult<Bound<'py, PyDict>> {
    let py = policy.py();
    let rules = PyList::empty(py);
    for rule in policy.getattr("rules")?.try_iter()? {
        rules.append(rule?.call_method0("serialize")?)?;
    }
    let data = PyDict::new(py);
    data.set_item("__type", "ExceptionRetryPolicy")?;
    data.set_item("rules", rules)?;
    data.set_item("default", policy.getattr("default")?.getattr("value")?)?;
    Ok(data)
}

#[pyfunction(name = "_deserialize_exception_policy")]
fn deserialize_exception_policy<'py>(
    cls: &Object<'py>,
    data: &Object<'py>,
) -> PyResult<Object<'py>> {
    let module = module(cls.py())?;
    let rule_cls = module.getattr("RetryRule")?;
    let rules = PyList::empty(cls.py());
    for rule in data.get_item("rules")?.try_iter()? {
        rules.append(rule_cls.call_method1("deserialize", (rule?,))?)?;
    }
    let default = module
        .getattr("RetryAction")?
        .call1((data.call_method1("get", ("default", "default"))?,))?;
    let kwargs = PyDict::new(cls.py());
    kwargs.set_item("rules", rules)?;
    kwargs.set_item("default", default)?;
    cls.call((), Some(&kwargs))
}

#[pyfunction(name = "_init_chain")]
fn init_chain(policy: &Object<'_>, policies: &Object<'_>) -> PyResult<()> {
    let py = policy.py();
    let base = module(py)?.getattr("RetryPolicy")?;
    if policies.is_instance(&base)? {
        return Err(PyTypeError::new_err(
            "ChainRetryPolicy takes a sequence of policies; wrap the single policy in a list.",
        ));
    }
    let policies = py
        .get_type::<PyList>()
        .call1((policies,))?
        .cast_into::<PyList>()?;
    if policies.is_empty() {
        return Err(PyValueError::new_err(
            "ChainRetryPolicy needs at least one policy.",
        ));
    }
    for (position, entry) in policies.iter().enumerate() {
        if !entry.is_instance(&base)? {
            return Err(PyTypeError::new_err(format!(
                "ChainRetryPolicy policies[{position}] must be a RetryPolicy, got {}.",
                type_name(&entry)?
            )));
        }
    }
    policy.setattr("policies", policies)
}

#[pyfunction(name = "_evaluate_chain")]
fn evaluate_chain<'py>(
    chain: &Object<'py>,
    exception: &Object<'py>,
    try_number: &Object<'py>,
    max_tries: &Object<'py>,
    context: &Object<'py>,
) -> PyResult<Object<'py>> {
    let py = chain.py();
    let default = action(py, "DEFAULT")?;
    let decision_cls = module(py)?.getattr("RetryDecision")?;
    let trail = PyList::empty(py);
    let separator = PyString::new(py, "; ");
    let args = PyDict::new(py);
    args.set_item("exception", exception)?;
    args.set_item("try_number", try_number)?;
    args.set_item("max_tries", max_tries)?;
    args.set_item("context", context)?;
    for policy in chain.getattr("policies")?.try_iter()? {
        let policy = policy?;
        let name = type_name(&policy)?;
        let decision = match policy.call_method("evaluate", (), Some(&args)) {
            Ok(decision) => decision,
            Err(error) if error.is_instance_of::<PyException>(py) => {
                let kwargs = PyDict::new(py);
                kwargs.set_item("exc_info", error.value(py))?;
                log(py)?.call_method(
                    "exception",
                    (
                        "%s raised while evaluating the retry policy; treated as no decision",
                        &name,
                    ),
                    Some(&kwargs),
                )?;
                trail.append(
                    PyString::new(py, "{}: raised {}")
                        .call_method1("format", (&name, type_name(error.value(py).as_any())?))?,
                )?;
                continue;
            }
            Err(error) => return Err(error),
        };
        if !decision.is_instance(&decision_cls)? {
            log(py)?.call_method1(
                "error",
                (
                    "%s returned %r instead of a RetryDecision; treated as no decision",
                    &name,
                    &decision,
                ),
            )?;
            trail.append(
                PyString::new(py, "{}: invalid decision").call_method1("format", (&name,))?,
            )?;
            continue;
        }
        let action = decision.getattr("action")?;
        let reason = decision.getattr("reason")?;
        if action.is(&default) {
            let reason = if reason.is_truthy()? {
                reason
            } else {
                PyString::new(py, "no decision").into_any()
            };
            trail.append(PyString::new(py, "{}: {}").call_method1("format", (name, reason))?)?;
            continue;
        }
        let reason = if reason.is_truthy()? {
            reason
        } else {
            action.getattr("value")?
        };
        let reason = if trail.is_empty() {
            PyString::new(py, "{}: {}").call_method1("format", (name, reason))?
        } else {
            let earlier = separator.call_method1("join", (&trail,))?;
            PyString::new(py, "{}: {} (after {})")
                .call_method1("format", (name, reason, earlier))?
        };
        let kwargs = PyDict::new(py);
        kwargs.set_item("reason", reason)?;
        return py
            .import("dataclasses")?
            .getattr("replace")?
            .call((decision,), Some(&kwargs));
    }
    let kwargs = PyDict::new(py);
    kwargs.set_item("action", default)?;
    kwargs.set_item(
        "reason",
        PyString::new(py, "no policy decided ({})")
            .call_method1("format", (separator.call_method1("join", (trail,))?,))?,
    )?;
    decision_cls.call((), Some(&kwargs))
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(validate_bounds, module)?)?;
    module.add_function(wrap_pyfunction!(init_rule, module)?)?;
    module.add_function(wrap_pyfunction!(exception_path, module)?)?;
    module.add_function(wrap_pyfunction!(matches, module)?)?;
    module.add_function(wrap_pyfunction!(serialize_rule, module)?)?;
    module.add_function(wrap_pyfunction!(deserialize_rule, module)?)?;
    module.add_function(wrap_pyfunction!(unsupported_serialize, module)?)?;
    module.add_function(wrap_pyfunction!(init_exception_policy, module)?)?;
    module.add_function(wrap_pyfunction!(evaluate_exception_policy, module)?)?;
    module.add_function(wrap_pyfunction!(serialize_exception_policy, module)?)?;
    module.add_function(wrap_pyfunction!(deserialize_exception_policy, module)?)?;
    module.add_function(wrap_pyfunction!(init_chain, module)?)?;
    module.add_function(wrap_pyfunction!(evaluate_chain, module)?)?;
    // Keep the Python data model and method binding for DAG and provider subclasses.
    let declarations =
        CStr::from_bytes_with_nul(concat!(include_str!("retry_policy/types.py"), "\0").as_bytes())
            .expect("retry policy declarations contain no NUL bytes");
    module.py().run(declarations, Some(&module.dict()), None)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || create_module(py).map(Bound::unbind))?
        .bind(py)
        .clone())
}
