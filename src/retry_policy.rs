use pyo3::exceptions::{
    PyAttributeError, PyException, PyImportError, PyNotImplementedError, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PyString, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.retry_policy";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

type Object<'py> = Bound<'py, PyAny>;

fn action<'py>(py: Python<'py>, name: &str) -> PyResult<Object<'py>> {
    module(py)?.getattr("RetryAction")?.getattr(name)
}

#[pyfunction]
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

#[pyfunction]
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

#[pyfunction]
fn exception_path<'py>(rule: &Object<'py>) -> PyResult<Object<'py>> {
    let paths = paths(rule)?;
    if paths.len() == 1 {
        return paths.get_item(0);
    }
    PyString::new(rule.py(), ",").call_method1("join", (paths,))
}

#[pyfunction]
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

#[pyfunction]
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

#[pyfunction]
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

#[pyfunction]
fn unsupported_serialize(policy: &Object<'_>) -> PyResult<()> {
    Err(PyNotImplementedError::new_err(format!(
        "{} must implement serialize()",
        type_name(policy)?
    )))
}

fn type_name<'py>(value: &Object<'py>) -> PyResult<Object<'py>> {
    value.get_type().getattr("__name__")
}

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

#[pyfunction]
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

#[pyfunction]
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

#[pyfunction]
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

#[pyfunction(signature = (chain, exception, try_number, max_tries, context=None))]
fn evaluate_chain<'py>(
    chain: &Object<'py>,
    exception: &Object<'py>,
    try_number: &Object<'py>,
    max_tries: &Object<'py>,
    context: Option<&Object<'py>>,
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

#[pyfunction(signature = (cls, reason=None))]
fn fail<'py>(cls: &Object<'py>, reason: Option<&Object<'py>>) -> PyResult<Object<'py>> {
    make_decision(cls, "FAIL", &[("reason", reason)])
}

#[pyfunction(signature = (cls, delay=None, reason=None))]
fn retry<'py>(
    cls: &Object<'py>,
    delay: Option<&Object<'py>>,
    reason: Option<&Object<'py>>,
) -> PyResult<Object<'py>> {
    make_decision(cls, "RETRY", &[("retry_delay", delay), ("reason", reason)])
}

#[pyfunction(signature = (cls, delay=None, *, max_reschedules=None, reschedule_timeout=None, reason=None))]
fn reschedule<'py>(
    cls: &Object<'py>,
    delay: Option<&Object<'py>>,
    max_reschedules: Option<&Object<'py>>,
    reschedule_timeout: Option<&Object<'py>>,
    reason: Option<&Object<'py>>,
) -> PyResult<Object<'py>> {
    make_decision(
        cls,
        "RESCHEDULE",
        &[
            ("retry_delay", delay),
            ("reason", reason),
            ("max_reschedules", max_reschedules),
            ("reschedule_timeout", reschedule_timeout),
        ],
    )
}

#[pyfunction]
fn default<'py>(cls: &Object<'py>) -> PyResult<Object<'py>> {
    make_decision(cls, "DEFAULT", &[])
}

fn make_decision<'py>(
    cls: &Object<'py>,
    selected: &str,
    fields: &[(&str, Option<&Object<'py>>)],
) -> PyResult<Object<'py>> {
    let kwargs = PyDict::new(cls.py());
    kwargs.set_item("action", action(cls.py(), selected)?)?;
    for (name, value) in fields {
        kwargs.set_item(name, value)?;
    }
    cls.call((), Some(&kwargs))
}

#[pyfunction(signature = (_instance, exception, try_number, max_tries, context=None))]
fn evaluate_abstract(
    _instance: &Object<'_>,
    exception: &Object<'_>,
    try_number: &Object<'_>,
    max_tries: &Object<'_>,
    context: Option<&Object<'_>>,
) {
    let _ = (exception, try_number, max_tries, context);
}

#[pyfunction]
fn deserialize_abstract(_cls: &Object<'_>, data: &Object<'_>) -> PyResult<()> {
    let _ = data;
    Err(PyNotImplementedError::new_err(()))
}

// Retain the distinction between an omitted action and an explicit None.
fn supplied_default<'py>(value: &Object<'py>) -> PyResult<Option<Object<'py>>> {
    Ok(Some(value.clone()))
}

#[pyfunction(signature = (policy, rules, default=None))]
fn init_exception(
    policy: &Object<'_>,
    rules: &Object<'_>,
    #[pyo3(from_py_with = supplied_default)] default: Option<Object<'_>>,
) -> PyResult<()> {
    let default = match default {
        Some(default) => default,
        None => action(policy.py(), "DEFAULT")?,
    };
    init_exception_policy(policy, rules, &default)
}

#[pyfunction(signature = (policy, exception, try_number, max_tries, context=None))]
fn evaluate_exception<'py>(
    policy: &Object<'py>,
    exception: &Object<'py>,
    try_number: &Object<'py>,
    max_tries: &Object<'py>,
    context: Option<&Object<'py>>,
) -> PyResult<Object<'py>> {
    let _ = (try_number, max_tries, context);
    evaluate_exception_policy(policy, exception)
}

fn exception_policy_init<'py>(
    module: &Bound<'py, PyModule>,
    functools: &Bound<'py, PyModule>,
    default: &Object<'py>,
) -> PyResult<Object<'py>> {
    let py = module.py();
    let init = functools.call_method1("partial", (wrap_pyfunction!(init_exception, module)?,))?;
    let signature = py.import("inspect")?.call_method1("signature", (&init,))?;
    let parameters = signature.getattr("parameters")?;
    // The Rust callable uses None as its omitted-argument marker.
    let options = PyDict::new(py);
    options.set_item("default", default)?;
    let default = parameters
        .get_item("default")?
        .call_method("replace", (), Some(&options))?;
    let options = PyDict::new(py);
    options.set_item(
        "parameters",
        PyTuple::new(
            py,
            [
                parameters.get_item("policy")?,
                parameters.get_item("rules")?,
                default,
            ],
        )?,
    )?;
    init.setattr(
        "__signature__",
        signature.call_method("replace", (), Some(&options))?,
    )?;
    functools.call_method1("partialmethod", (init,))
}

fn namespace<'py>(py: Python<'py>, doc: &str) -> PyResult<Bound<'py, PyDict>> {
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item("__doc__", doc)?;
    Ok(ns)
}

fn fields(
    namespace: &Bound<'_, PyDict>,
    fields: &[(&str, &str, Option<Object<'_>>)],
) -> PyResult<()> {
    let annotations = PyDict::new(namespace.py());
    for (name, annotation, default) in fields {
        annotations.set_item(name, annotation)?;
        if let Some(default) = default {
            namespace.set_item(name, default)?;
        }
    }
    namespace.set_item("__annotations__", annotations)
}

fn register_types(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let builtins = py.import("builtins")?;
    let class = py.get_type::<pyo3::types::PyType>();
    let classmethod = builtins.getattr("classmethod")?;
    let functools = py.import("functools")?;
    let partialmethod = functools.getattr("partialmethod")?;
    let dataclasses = py.import("dataclasses")?;
    let dataclass = dataclasses.getattr("dataclass")?;
    let abc = py.import("abc")?;
    let empty_bases = PyTuple::empty(py);
    let none = py.None().into_bound(py);

    module.add(
        "log",
        py.import("logging")?
            .call_method1("getLogger", (MODULE_PATH,))?,
    )?;
    module.add("timedelta", py.import("datetime")?.getattr("timedelta")?)?;
    let exception_type = class.get_item(builtins.getattr("BaseException")?)?;
    module.add(
        "ExceptionSpec",
        exception_type.bitor(builtins.getattr("str")?)?,
    )?;

    let enum_options = PyDict::new(py);
    enum_options.set_item("module", MODULE_PATH)?;
    let retry_action = py.import("enum")?.getattr("Enum")?.call(
        (
            "RetryAction",
            [
                ("RETRY", "retry"),
                ("FAIL", "fail"),
                ("DEFAULT", "default"),
                ("RESCHEDULE", "reschedule"),
            ]
            .to_vec(),
        ),
        Some(&enum_options),
    )?;
    retry_action.setattr("__doc__", "What should happen after a failure.")?;
    module.add("RetryAction", &retry_action)?;

    let decision = namespace(py, "The result of evaluating a retry policy.")?;
    fields(
        &decision,
        &[
            (
                "action",
                "RetryAction",
                Some(retry_action.getattr("DEFAULT")?),
            ),
            ("retry_delay", "timedelta | None", Some(none.clone())),
            ("reason", "str | None", Some(none.clone())),
            ("max_reschedules", "int | None", Some(none.clone())),
            ("reschedule_timeout", "timedelta | None", Some(none.clone())),
        ],
    )?;
    decision.set_item(
        "__post_init__",
        partialmethod.call1((wrap_pyfunction!(validate_bounds, module)?,))?,
    )?;
    for (name, function) in [
        ("fail", wrap_pyfunction!(fail, module)?),
        ("retry", wrap_pyfunction!(retry, module)?),
        ("reschedule", wrap_pyfunction!(reschedule, module)?),
        ("default", wrap_pyfunction!(default, module)?),
    ] {
        decision.set_item(name, classmethod.call1((function,))?)?;
    }
    let frozen = PyDict::new(py);
    frozen.set_item("frozen", true)?;
    let decision = class.call1(("RetryDecision", &empty_bases, decision))?;
    module.add("RetryDecision", dataclass.call((decision,), Some(&frozen))?)?;

    let rule = namespace(
        py,
        "Map an exception class or dotted import path to a retry action.",
    )?;
    let cache = PyDict::new(py);
    cache.set_item("default", py.get_type::<PyAny>())?;
    for flag in ["init", "repr", "compare"] {
        cache.set_item(flag, false)?;
    }
    fields(
        &rule,
        &[
            ("exception", "ExceptionSpec | list[ExceptionSpec]", None),
            (
                "action",
                "RetryAction",
                Some(retry_action.getattr("RETRY")?),
            ),
            ("retry_delay", "timedelta | None", Some(none.clone())),
            ("reason", "str | None", Some(none.clone())),
            ("match_subclasses", "bool", Some(builtins.getattr("True")?)),
            ("max_reschedules", "int | None", Some(none.clone())),
            ("reschedule_timeout", "timedelta | None", Some(none.clone())),
            (
                "_resolved_classes",
                "list[type[BaseException]] | None | object",
                Some(dataclasses.getattr("field")?.call((), Some(&cache))?),
            ),
        ],
    )?;
    for (name, function) in [
        ("__post_init__", wrap_pyfunction!(init_rule, module)?),
        ("matches", wrap_pyfunction!(matches, module)?),
        ("serialize", wrap_pyfunction!(serialize_rule, module)?),
    ] {
        rule.set_item(name, partialmethod.call1((function,))?)?;
    }
    rule.set_item(
        "exception_path",
        builtins
            .getattr("property")?
            .call1((wrap_pyfunction!(exception_path, module)?,))?,
    )?;
    rule.set_item(
        "deserialize",
        classmethod.call1((wrap_pyfunction!(deserialize_rule, module)?,))?,
    )?;
    let rule = class.call1(("RetryRule", &empty_bases, rule))?;
    module.add("RetryRule", dataclass.call1((rule,))?)?;

    let policy = namespace(
        py,
        "Base class for custom retry policies evaluated in the task worker.",
    )?;
    let evaluate = functools
        .getattr("partial")?
        .call1((wrap_pyfunction!(evaluate_abstract, module)?,))?;
    let evaluate = abc.getattr("abstractmethod")?.call1((evaluate,))?;
    policy.set_item("evaluate", partialmethod.call1((evaluate,))?)?;
    policy.set_item(
        "serialize",
        partialmethod.call1((wrap_pyfunction!(unsupported_serialize, module)?,))?,
    )?;
    policy.set_item(
        "deserialize",
        classmethod.call1((wrap_pyfunction!(deserialize_abstract, module)?,))?,
    )?;
    let policy = abc.getattr("ABCMeta")?.call1((
        "RetryPolicy",
        PyTuple::new(py, [abc.getattr("ABC")?])?,
        policy,
    ))?;
    module.add("RetryPolicy", &policy)?;

    let bases = PyTuple::new(py, [policy])?;
    let exception_policy = namespace(py, "Use the first rule that matches the task exception.")?;
    exception_policy.set_item(
        "__init__",
        exception_policy_init(module, &functools, &retry_action.getattr("DEFAULT")?)?,
    )?;
    for (name, function) in [
        ("evaluate", wrap_pyfunction!(evaluate_exception, module)?),
        (
            "serialize",
            wrap_pyfunction!(serialize_exception_policy, module)?,
        ),
    ] {
        exception_policy.set_item(name, partialmethod.call1((function,))?)?;
    }
    exception_policy.set_item(
        "deserialize",
        classmethod.call1((wrap_pyfunction!(deserialize_exception_policy, module)?,))?,
    )?;
    module.add(
        "ExceptionRetryPolicy",
        class.call1(("ExceptionRetryPolicy", &bases, exception_policy))?,
    )?;

    let chain = namespace(
        py,
        "Consult policies in order until one returns a decision other than DEFAULT.",
    )?;
    for (name, function) in [
        ("__init__", wrap_pyfunction!(init_chain, module)?),
        ("evaluate", wrap_pyfunction!(evaluate_chain, module)?),
    ] {
        chain.set_item(name, partialmethod.call1((function,))?)?;
    }
    module.add(
        "ChainRetryPolicy",
        class.call1(("ChainRetryPolicy", &bases, chain))?,
    )?;
    module.add(
        "__all__",
        vec![
            "ChainRetryPolicy",
            "ExceptionRetryPolicy",
            "RetryAction",
            "RetryDecision",
            "RetryPolicy",
            "RetryRule",
        ],
    )
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    // The loader installs the module in sys.modules before the dataclasses inspect it.
    register_types(module)
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || create_module(py).map(Bound::unbind))?
        .bind(py)
        .clone())
}
