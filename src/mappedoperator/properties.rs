use super::*;

#[pyfunction]
fn read<'p>(key: &str, s: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = s.py();
    match key {
        "operator_name" => return s.getattr("_operator_name"),
        "roots" | "leaves" => return Ok(PyList::new(py, [s])?.into_any()),
        "output" => return xcom(py)?.call((), Some(&[("operator", s)].into_py_dict(py)?)),
        _ => {}
    }
    if let Some(name) = key.strip_prefix("has_") {
        return Ok(s
            .getattr(name)?
            .is_truthy()?
            .into_pyobject(py)?
            .to_owned()
            .into_any());
    }
    let opts = s.getattr("partial_kwargs")?;
    let value = match opts.cast::<PyDict>()?.get_item(key)? {
        Some(v) => v,
        None => match key {
            "email_on_retry" | "email_on_failure" => true.into_pyobject(py)?.to_owned().into_any(),
            "inlets" | "outlets" => PyList::empty(py).into_any(),
            "executor_config" => PyDict::new(py).into_any(),
            "retry_exponential_backoff" => 0_i32.into_pyobject(py)?.into_any(),
            "pool" => sym(py, ABSTRACT, "DEFAULT_POOL_NAME")?,
            "owner"
            | "trigger_rule"
            | "ignore_first_depends_on_past"
            | "wait_for_past_depends_before_skipping"
            | "retries"
            | "queue"
            | "pool_slots"
            | "retry_delay"
            | "priority_weight"
            | "weight_rule"
            | "executor" => sym(
                py,
                ABSTRACT,
                &format!("DEFAULT_{}", key.to_ascii_uppercase()),
            )?,
            _ => py.None().into_bound(py),
        },
    };
    match key {
        "task_display_name" if !value.is_truthy()? => s.getattr("task_id"),
        "is_setup"
        | "is_teardown"
        | "depends_on_past"
        | "ignore_first_depends_on_past"
        | "wait_for_past_depends_before_skipping"
        | "wait_for_downstream"
        | "allow_nested_operators" => {
            Ok(value.is_truthy()?.into_pyobject(py)?.to_owned().into_any())
        }
        "retry_exponential_backoff" if value.is(&true.into_pyobject(py)?) => {
            Ok(2.0_f64.into_pyobject(py)?.into_any())
        }
        "retry_exponential_backoff" => sym(py, "builtins", "float")?.call1((value,)),
        _ if key.ends_with("_callback") && !value.is_truthy()? => Ok(PyList::empty(py).into_any()),
        _ => Ok(value),
    }
}

#[pyfunction]
fn write(key: &str, s: Obj<'_>, value: Obj<'_>) -> PyResult<()> {
    s.getattr("partial_kwargs")?.set_item(key, value)
}

pub(super) fn install<'p>(m: &Bound<'p, PyModule>, ns: &Dict<'p>) -> PyResult<()> {
    let py = m.py();
    let partial = sym(py, "functools", "partial")?;
    let prop = sym(py, "builtins", "property")?;
    let getter = wrap_pyfunction!(read, m)?;
    let setter = wrap_pyfunction!(write, m)?;
    for key in [
        "operator_name",
        "roots",
        "leaves",
        "output",
        "task_display_name",
        "email",
        "email_on_failure",
        "email_on_retry",
        "resources",
        "has_on_execute_callback",
        "has_on_failure_callback",
        "has_on_retry_callback",
        "has_on_success_callback",
        "has_on_skipped_callback",
        "has_retry_policy",
        "run_as_user",
        "executor",
        "executor_config",
        "doc",
        "doc_md",
        "doc_json",
        "doc_yaml",
        "doc_rst",
        "allow_nested_operators",
    ] {
        ns.set_item(key, prop.call1((partial.call1((&getter, key))?,))?)?;
    }
    for key in [
        "owner",
        "map_index_template",
        "trigger_rule",
        "is_setup",
        "is_teardown",
        "depends_on_past",
        "ignore_first_depends_on_past",
        "wait_for_past_depends_before_skipping",
        "wait_for_downstream",
        "retries",
        "queue",
        "pool",
        "pool_slots",
        "execution_timeout",
        "max_retry_delay",
        "retry_delay",
        "retry_exponential_backoff",
        "retry_policy",
        "priority_weight",
        "weight_rule",
        "max_active_tis_per_dag",
        "max_active_tis_per_dagrun",
        "on_execute_callback",
        "on_failure_callback",
        "on_retry_callback",
        "on_success_callback",
        "on_skipped_callback",
        "inlets",
        "outlets",
        "render_template_as_native_obj",
    ] {
        ns.set_item(
            key,
            prop.call1((
                partial.call1((&getter, key))?,
                partial.call1((&setter, key))?,
            ))?,
        )?;
    }
    Ok(())
}
