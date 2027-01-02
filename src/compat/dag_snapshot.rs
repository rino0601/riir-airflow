//! Convert the SDK's DAG and operator fields to Airflow serialization v3.
use super::python::sdk::definitions::{taskgroup, xcom_arg};
use crate::dag_store::Snapshot;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList, PySet};
type Obj<'py> = Bound<'py, PyAny>;

fn digest(py: Python<'_>, text: &str) -> PyResult<String> {
    py.import("hashlib")?
        .call_method1("md5", (PyBytes::new(py, text.as_bytes()),))?
        .call_method0("hexdigest")?
        .extract()
}

fn fields<'py>(object: &Obj<'py>, names: &[&str]) -> PyResult<Bound<'py, PyDict>> {
    let data = PyDict::new(object.py());
    for &name in names {
        let value = object.getattr(name)?;
        if value.is_instance_of::<PySet>() {
            let mut values = value
                .extract::<std::collections::HashSet<String>>()?
                .into_iter()
                .collect::<Vec<_>>();
            values.sort();
            data.set_item(name, values)?;
        } else if !value.is_none() || name == "_group_id" {
            data.set_item(name, value)?;
        }
    }
    Ok(data)
}

fn active(obj: &Obj<'_>, names: &[&str]) -> PyResult<bool> {
    for &name in names {
        if obj.hasattr(name)? && obj.getattr(name)?.is_truthy()? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn serialized_asset<'py>(
    item: &Obj<'py>,
    products: Option<&mut Vec<(String, String, &'static str)>>,
) -> PyResult<Option<Bound<'py, PyDict>>> {
    let py = item.py();
    let wrapper = PyDict::new(py);
    let mut dependencies = Vec::new();
    let Some(asset) = asset_condition(item, &mut dependencies)? else {
        return Ok(None);
    };
    let kind = asset.as_any().get_item("__type")?;
    if let Some(products) = products
        && (kind.eq("asset")? || kind.eq("asset_alias")?)
    {
        products.extend(dependencies);
    }
    wrapper.set_item("__type", kind)?;
    asset.del_item("__type")?;
    wrapper.set_item("__var", asset)?;
    Ok(Some(wrapper))
}

fn qualified(value: &Obj<'_>) -> PyResult<String> {
    let class = value.get_type();
    Ok(format!(
        "{}.{}",
        class.getattr("__module__")?,
        class.getattr("__qualname__")?
    ))
}

fn kubernetes_data<'py>(value: &Obj<'py>, client: &Obj<'py>) -> PyResult<Obj<'py>> {
    client
        .getattr("ApiClient")?
        .call0()?
        .call_method1("sanitize_for_serialization", (value,))
}

fn table_properties(options: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = options.py();
    let keys = super::python::sdk::definitions::variable::fernet_keys(py)?;
    let Ok(cipher) = crate::dag_test::secret_cipher(&keys) else {
        return Err(PyErr::from_value(
            py.import("airflow.exceptions")?
                .getattr("AirflowException")?
                .call1(("Invalid Fernet key",))?,
        ));
    };
    let result = PyDict::new(py);
    if !options.is_none() {
        for entry in options.call_method0("items")?.try_iter()? {
            let entry = entry?;
            let bytes = entry.get_item(1)?.call_method1("encode", ("utf-8",))?;
            let value = match &cipher {
                Some(cipher) => cipher.encrypt(bytes.cast::<PyBytes>()?.as_bytes()),
                None => bytes
                    .call_method1("decode", ("utf-8",))?
                    .extract::<String>()?,
            };
            result.set_item(entry.get_item(0)?, value)?;
        }
    }
    Ok(result.into_any())
}

// Deadline intervals and callback arguments use SDK serde, not v3 field tags.
fn deadline_value(value: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = value.py();
    if value.is_none()
        || value.is_instance_of::<pyo3::types::PyInt>()
        || value.is_exact_instance_of::<pyo3::types::PyFloat>()
        || value.is_instance_of::<pyo3::types::PyString>()
    {
        return Ok(value);
    }
    if let Ok(dict) = value.cast::<PyDict>() {
        let result = PyDict::new(py);
        for (key, item) in dict.iter() {
            result.set_item(key.str()?, deadline_value(item)?)?;
        }
        return Ok(result.into_any());
    }
    if value.is_instance_of::<PyList>() {
        let items = PyList::empty(py);
        for v in value.try_iter()? {
            items.append(deadline_value(v?)?)?;
        }
        return Ok(items.into_any());
    }
    let class = if value.hasattr("_asdict")?
        && value.hasattr("_fields")?
        && value.hasattr("_field_defaults")?
    {
        String::from("builtins.tuple")
    } else {
        qualified(&value)?
    };
    let (version, content) = match class.as_str() {
        "datetime.timedelta" => (2, value.call_method0("total_seconds")?),
        "datetime.date" | "pendulum.date.Date" => (2, value.call_method0("isoformat")?),
        "datetime.datetime" | "pendulum.datetime.DateTime" => {
            let data = PyDict::new(py);
            data.set_item("timestamp", value.call_method0("timestamp")?)?;
            let zone = value.getattr("tzinfo")?;
            if zone.is_none() {
                data.set_item("tz", py.None())?;
            } else {
                let tz = PyList::empty(py);
                tz.append(encode_zone(zone.clone())?)?;
                tz.append(qualified(&zone)?)?;
                tz.append(1)?;
                tz.append(true)?;
                data.set_item("tz", tz)?;
            }
            (2, data.into_any())
        }
        "builtins.set" | "builtins.tuple" | "builtins.frozenset" => {
            (1, py.import("builtins")?.call_method1("list", (&value,))?)
        }
        // Optional SDK serializers operate on values supplied by the DAG.
        "numpy.int8" | "numpy.int16" | "numpy.int32" | "numpy.int64" | "numpy.uint8"
        | "numpy.uint16" | "numpy.uint32" | "numpy.uint64" | "numpy.bool" | "numpy.bool_" => {
            (1, value.call_method0("item")?)
        }
        "numpy.float16" | "numpy.float32" | "numpy.float64" | "numpy.complex64"
        | "numpy.complex128" => (1, py.import("builtins")?.call_method1("float", (&value,))?),
        _ if value.is_instance_of::<pyo3::types::PyFloat>() => return Ok(value),
        "pandas.DataFrame" | "pandas.core.frame.DataFrame" => {
            let kwargs = PyDict::new(py);
            kwargs.set_item("engine", "pyarrow")?;
            kwargs.set_item("compression", "snappy")?;
            let parquet = value.call_method("to_parquet", (), Some(&kwargs))?;
            (1, parquet.call_method0("hex")?.call_method0("upper")?)
        }
        "kubernetes.client.models.v1_pod.V1Pod"
        | "kubernetes.client.models.v1_resource_requirements.V1ResourceRequirements" => {
            let client = py
                .import("sys")?
                .getattr("modules")?
                .get_item("kubernetes.client")?;
            (1, kubernetes_data(&value, &client)?)
        }
        "deltalake.table.DeltaTable" => {
            let data = PyDict::new(py);
            data.set_item("table_uri", value.getattr("table_uri")?)?;
            data.set_item("version", value.call_method0("version")?)?;
            data.set_item(
                "storage_options",
                table_properties(value.getattr("_storage_options")?)?,
            )?;
            (1, data.into_any())
        }
        "pyiceberg.table.Table" => {
            let data = PyDict::new(py);
            data.set_item("identifier", value.getattr("_identifier")?)?;
            data.set_item(
                "catalog_properties",
                table_properties(value.getattr("catalog")?.getattr("properties")?)?,
            )?;
            (1, data.into_any())
        }
        _ if value.hasattr("__pydantic_fields__")?
            && value.hasattr("__pydantic_validator__")?
            && !value.hasattr("__dataclass_fields__")? =>
        {
            let kwargs = PyDict::new(py);
            kwargs.set_item("mode", "json")?;
            (1, value.call_method("model_dump", (), Some(&kwargs))?)
        }
        "decimal.Decimal" => {
            let exponent = value.call_method0("as_tuple")?.getattr("exponent")?;
            let cast = if exponent.is_instance_of::<pyo3::types::PyInt>() && exponent.ge(0)? {
                "int"
            } else {
                "float"
            };
            (1, py.import("builtins")?.call_method1(cast, (&value,))?)
        }
        "uuid.UUID" => (1, value.str()?.into_any()),
        _ => {
            let data = if value.hasattr("serialize")? {
                value.call_method0("serialize")?
            } else if py
                .import("dataclasses")?
                .call_method1("is_dataclass", (&value,))?
                .is_truthy()?
            {
                py.import("dataclasses")?
                    .call_method1("asdict", (&value,))?
            } else if py
                .import("attrs")?
                .call_method1("has", (value.get_type(),))?
                .is_truthy()?
            {
                // A recursive asdict would discard nested class names and versions.
                let fields = PyDict::new(py);
                for field in py
                    .import("attrs")?
                    .call_method1("fields", (value.get_type(),))?
                    .try_iter()?
                {
                    let field = field?;
                    if field.getattr("init")?.is_truthy()? {
                        let name = field.getattr("name")?.extract::<String>()?;
                        fields.set_item(&name, value.getattr(name.as_str())?)?;
                    }
                }
                fields.into_any()
            } else {
                return Err(pyo3::exceptions::PyTypeError::new_err(format!(
                    "Unsupported deadline value {class}"
                )));
            };
            (
                value
                    .get_type()
                    .getattr("__version__")
                    .map_or(Ok(0), |v| v.extract::<i32>())?,
                data,
            )
        }
    };
    let encoded = PyDict::new(py);
    encoded.set_item("__classname__", class)?;
    encoded.set_item("__version__", version)?;
    encoded.set_item("__data__", deadline_value(content)?)?;
    Ok(encoded.into_any())
}

fn deadline<'py>(alert: &Obj<'py>) -> PyResult<Bound<'py, PyDict>> {
    let py = alert.py();
    let data = PyDict::new(py);
    data.set_item("name", alert.getattr("name")?)?;
    let reference = alert.getattr("reference")?;
    let definition = reference.call_method0("serialize_reference")?;
    if !reference
        .get_type()
        .getattr("__module__")?
        .eq("airflow.sdk.definitions.deadline")?
    {
        definition.set_item("__class_path", qualified(&reference)?)?;
    }
    data.set_item("reference", definition)?;
    for name in ["interval", "callback"] {
        data.set_item(name, deadline_value(alert.getattr(name)?)?)?;
    }
    Ok(data)
}

fn serialized_value(value: Obj<'_>) -> PyResult<Obj<'_>> {
    encode_value(value, None)
}

fn encode_value<'py>(
    value: Obj<'py>,
    products: Option<&mut Vec<(String, String, &'static str)>>,
) -> PyResult<Obj<'py>> {
    let py = value.py();
    if value.is_instance_of::<pyo3::types::PyFloat>() && !value.extract::<f64>()?.is_finite() {
        return Ok(value.str()?.into_any());
    }
    if value.is_none()
        || value.is_instance_of::<pyo3::types::PyInt>()
        || value.is_instance_of::<pyo3::types::PyString>()
        || value.is_instance_of::<pyo3::types::PyFloat>()
    {
        return Ok(value);
    }
    let (kind, content) = if let Ok(dict) = value.cast::<PyDict>() {
        let values = PyDict::new(py);
        for (key, item) in dict.iter() {
            values.set_item(key.str()?, serialized_value(item)?)?;
        }
        ("dict", values.into_any())
    } else if value.is_instance_of::<PySet>() {
        let items = PyList::empty(py);
        for item in value.try_iter()? {
            items.append(serialized_value(item?)?)?;
        }
        let sorted = match py.import("builtins")?.call_method1("sorted", (&items,)) {
            Err(e) if e.is_instance_of::<pyo3::exceptions::PyTypeError>(py) => items.into_any(),
            other => other?,
        };
        ("set", sorted)
    } else if value.is_instance_of::<PyList>() || value.is_instance_of::<pyo3::types::PyTuple>() {
        let items = PyList::empty(py);
        for item in value.try_iter()? {
            items.append(serialized_value(item?)?)?;
        }
        if value.is_instance_of::<PyList>() {
            return Ok(items.into_any());
        }
        ("tuple", items.into_any())
    } else if value.is_instance(
        &py.import(crate::compat::python::sdk::definitions::param::MODULE_PATH)?
            .getattr("ArgNotSet")?,
    )? {
        ("arg_not_set", py.None().into_bound(py))
    } else if value.is_instance(&py.import("datetime")?.getattr("datetime")?)? {
        ("datetime", value.call_method0("timestamp")?)
    } else if value.is_instance(&py.import("datetime")?.getattr("timedelta")?)? {
        ("timedelta", value.call_method0("total_seconds")?)
    } else if let Ok(arg) =
        value.extract::<PyRef<super::python::sdk::definitions::mappedoperator::MappedArgument>>()
    {
        let data = PyDict::new(py);
        data.set_item("input", expansion(arg.input.bind(py).clone())?)?;
        data.set_item("key", &arg.key)?;
        ("mapped_argument", data.into_any())
    } else if value.is_instance(&py.import(xcom_arg::MODULE_PATH)?.getattr("XComArg")?)? {
        (
            "xcomref",
            py.import(xcom_arg::MODULE_PATH)?
                .call_method1("serialize_xcom_arg", (&value,))?,
        )
    } else if value.is_instance(
        &py.import("airflow.sdk.definitions.param")?
            .getattr("Param")?,
    )? {
        ("param", encoded_param(&value)?.into_any())
    } else if value.is_instance_of::<crate::compat::operator_resources::Resources>() {
        return value.call_method0("to_dict");
    } else if value.is_instance(&py.import("builtins")?.getattr("KeyError")?)?
        || value.is_instance(&py.import("builtins")?.getattr("AttributeError")?)?
    {
        let error = PyDict::new(py);
        error.set_item("exc_cls_name", value.get_type().name()?)?;
        error.set_item("args", PyList::new(py, [value.getattr("args")?])?)?;
        error.set_item("kwargs", PyDict::new(py))?;
        ("base_exc_ser", serialized_value(error.into_any())?)
    } else if value.hasattr("serialize")?
        && value.is_instance(
            &py.import("airflow.exceptions")?
                .getattr("AirflowException")?,
        )?
    {
        let args = value.call_method0("serialize")?;
        let error = PyDict::new(py);
        for (i, k) in ["exc_cls_name", "args", "kwargs"].iter().enumerate() {
            error.set_item(*k, args.get_item(i)?)?;
        }
        ("airflow_exc_ser", serialized_value(error.into_any())?)
    } else if value.get_type().name()?.eq("V1Pod")
        && let Some(client) = py
            .import("sys")?
            .getattr("modules")?
            .cast::<PyDict>()?
            .get_item("kubernetes.client")?
        && value.is_instance(&client.getattr("V1Pod")?)?
    {
        ("k8s.V1Pod", kubernetes_data(&value, &client)?)
    } else if value.is_callable() {
        return hook_source(&value);
    } else if value.is_instance(
        &py.import("airflow.sdk.definitions.deadline")?
            .getattr("DeadlineAlert")?,
    )? {
        ("deadline_alert", deadline(&value)?.into_any())
    } else if value.is_instance(
        &py.import("dateutil.relativedelta")?
            .getattr("relativedelta")?,
    )? {
        let attrs = PyDict::new(py);
        for (k, v) in value.getattr("__dict__")?.cast::<PyDict>()?.iter() {
            let name = k.extract::<&str>()?;
            if name.starts_with('_') || !v.is_truthy()? {
                continue;
            }
            if name == "weekday" {
                let day = PyList::new(py, [v.getattr("weekday")?])?;
                if active(&v, &["n"])? {
                    day.append(v.getattr("n")?)?;
                }
                attrs.set_item(k, day)?;
            } else {
                attrs.set_item(k, v)?;
            }
        }
        ("relativedelta", attrs.into_any())
    } else if value.is_instance(&py.import("pendulum")?.getattr("Timezone")?)?
        || value.is_instance(&py.import("pendulum")?.getattr("FixedTimezone")?)?
    {
        ("timezone", encode_zone(value)?)
    } else if value.is_instance(
        &py.import("airflow.sdk.bases.operator")?
            .getattr("BaseOperator")?,
    )? {
        // Operator values can refer back to themselves through executor_config.
        thread_local! {
            static ACTIVE: std::cell::RefCell<Vec<Py<PyAny>>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        if ACTIVE.with_borrow(|stack| stack.iter().any(|op| value.is(op))) {
            return Err(pyo3::exceptions::PyRecursionError::new_err(
                "Circular operator reference",
            ));
        }
        ACTIVE.with_borrow_mut(|stack| stack.push(value.clone().unbind()));
        // Only top-level tasks contribute outlet dependencies.
        let result = operator(&value, &mut Vec::new());
        ACTIVE.with_borrow_mut(Vec::pop);
        return Ok(result?.into_any());
    } else if let Some(asset) = serialized_asset(&value, products)? {
        return Ok(asset.into_any());
    } else {
        return Ok(value.str()?.into_any());
    };
    let wrapper = PyDict::new(py);
    wrapper.set_item("__type", kind)?;
    wrapper.set_item("__var", content)?;
    Ok(wrapper.into_any())
}

fn encoded_param<'py>(param: &Obj<'py>) -> PyResult<Bound<'py, PyDict>> {
    let py = param.py();
    let entry = PyDict::new(py);
    entry.set_item(
        "__class",
        format!(
            "{}.{}",
            param.getattr("__module__")?,
            param.get_type().name()?
        ),
    )?;
    for name in ["value", "description", "schema", "source"] {
        let value = param.getattr(name)?;
        entry.set_item(
            if name == "value" { "default" } else { name },
            serialized_value(value)?,
        )?;
    }
    Ok(entry)
}

fn params<'py>(owner: &Obj<'py>) -> PyResult<Bound<'py, PyList>> {
    let py = owner.py();
    let params = owner.getattr("params")?;
    let result = PyList::empty(py);
    for key in params.try_iter()? {
        let key = key?;
        let param = params.call_method1("get_param", (&key,))?;
        let entry = encoded_param(&param)?;
        result.append((key, entry))?;
    }
    Ok(result)
}

fn hook_source<'py>(hook: &Obj<'py>) -> PyResult<Obj<'py>> {
    let py = hook.py();
    let inspect = py.import("inspect")?;
    let function = if hook.is_instance(&py.import("functools")?.getattr("partial")?)? {
        hook.getattr("func")?
    } else {
        hook.clone()
    };
    for target in [function.clone(), function.getattr("__call__")?] {
        match inspect.call_method1("getsource", (target,)) {
            Ok(source) => return Ok(source),
            Err(err) if err.is_instance_of::<pyo3::exceptions::PyTypeError>(py) => (),
            Err(err) => return Err(err),
        }
    }
    Ok(pyo3::types::PyString::new(
        py,
        &format!("No source code available for {}", function.get_type()),
    )
    .into_any())
}

fn expansion(input: Obj<'_>) -> PyResult<Bound<'_, PyDict>> {
    let data = PyDict::new(input.py());
    data.set_item("type", input.getattr("EXPAND_INPUT_TYPE")?)?;
    data.set_item("value", serialized_value(input.getattr("value")?)?)?;
    Ok(data)
}

fn callback_flag(target: &Bound<'_, PyDict>, name: &str, value: &Obj<'_>) -> PyResult<bool> {
    if !matches!(
        name,
        "on_execute_callback"
            | "on_success_callback"
            | "on_failure_callback"
            | "on_retry_callback"
            | "on_skipped_callback"
            | "retry_policy"
    ) {
        return Ok(false);
    }
    if value.is_truthy()? {
        target.set_item(format!("has_{name}"), true)?;
    }
    Ok(true)
}

fn callable_name(mut callable: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = callable.py();
    let partial = py.import("functools")?.getattr("partial")?;
    while callable.is_instance(&partial)? && !callable.hasattr("__qualname__")? {
        callable = callable.getattr("func")?;
    }
    let name = if callable.hasattr("__qualname__")? {
        callable.getattr("__qualname__")?
    } else if callable.hasattr("__name__")? {
        callable.getattr("__name__")?
    } else {
        callable.get_type().getattr("__qualname__")?
    };
    Ok(name)
}

fn operator<'py>(
    task: &Obj<'py>,
    products: &mut Vec<(String, String, &'static str)>,
) -> PyResult<Bound<'py, PyDict>> {
    let mapped = active(task, &["_is_mapped"])?;
    let py = task.py();
    let data = PyDict::new(py);
    if active(task, &["operator_extra_links"])? {
        let links = PyDict::new(py);
        let mut extra = task.getattr("operator_extra_links")?;
        if extra.is_instance(&py.import("builtins")?.getattr("property")?)? {
            extra = extra.call_method1("__get__", (task,))?;
        }
        for link in extra.try_iter()? {
            let link = link?;
            links.set_item(link.getattr("name")?, link.getattr("xcom_key")?)?;
        }
        data.set_item("_operator_extra_links", links)?;
    }
    for (name, key) in [
        ("inherits_from_empty_operator", "_is_empty"),
        ("inherits_from_skipmixin", "_can_skip_downstream"),
        ("is_stub", "is_stub"),
    ] {
        if active(task, &[name])? {
            data.set_item(key, true)?;
        }
    }
    if !mapped && active(task, &["executor_config"])? {
        data.set_item(
            "executor_config",
            serialized_value(task.getattr("executor_config")?)?,
        )?;
    }
    if active(task, &["start_trigger_args"])? {
        let args = task.getattr("start_trigger_args")?;
        let trigger = fields(&args, &["trigger_cls", "next_method"])?;
        trigger.set_item("__type", "START_TRIGGER_ARGS")?;
        for key in ["trigger_kwargs", "next_kwargs"] {
            trigger.set_item(key, serialized_value(args.getattr(key)?)?)?;
        }
        let timeout = args.getattr("timeout")?;
        trigger.set_item(
            "timeout",
            if timeout.is_truthy()? {
                timeout.call_method0("total_seconds")?
            } else {
                py.None().into_bound(py)
            },
        )?;
        data.set_item("start_trigger_args", trigger)?;
    }
    for name in task.call_method0("get_serialized_fields")?.try_iter()? {
        let name = name?.extract::<String>()?;
        if matches!(
            name.as_str(),
            "params"
                | "executor_config"
                | "start_trigger_args"
                | "inlets"
                | "outlets"
                | "downstream_task_ids"
                | "_needs_expansion"
        ) {
            continue;
        }
        let value = task.getattr(&name)?;
        if !value.is_none() {
            let value = match name.as_str() {
                "_pre_execute_hook" | "_post_execute_hook" if value.is_callable() => {
                    hook_source(&value)?
                }
                "resources" => value.call_method0("to_dict")?,
                "start_date" | "end_date" => {
                    // A nested task may be detached or belong to a different DAG.
                    let dag = task.call_method0("get_dag")?;
                    if !dag.is_none() && value.eq(dag.getattr(&name)?)? {
                        continue;
                    }
                    value.call_method0("timestamp")?
                }
                "execution_timeout" | "retry_delay" | "max_retry_delay" => {
                    value.call_method0("total_seconds")?
                }
                "weight_rule"
                    if !value.is_instance_of::<pyo3::types::PyString>()
                        && !value.hasattr("value")? =>
                {
                    pyo3::types::PyString::new(py, &qualified(&value)?).into_any()
                }
                "weight_rule" | "trigger_rule" => value.getattr("value").unwrap_or(value),
                _ => value,
            };
            data.set_item(name, value)?;
        }
    }
    for field in ["inlets", "outlets"] {
        if !active(task, &[field])? {
            continue;
        }
        let entries = PyList::empty(py);
        for item in task.getattr(field)?.try_iter()? {
            entries.append(encode_value(
                item?,
                (field == "outlets").then_some(&mut *products),
            )?)?;
        }
        data.set_item(field, entries)?;
    }
    let parameters = params(task)?;
    if !parameters.is_empty() {
        data.set_item("params", parameters)?;
    }
    if active(task, &["python_callable"])? {
        let name = callable_name(task.getattr("python_callable")?)?;
        data.set_item("python_callable_name", name)?;
    }

    if mapped {
        let attr = task.getattr("_expand_input_attr")?;
        data.set_item(
            attr,
            expansion(task.call_method0("_get_specified_expand_input")?)?,
        )?;
        let partial = PyDict::new(py);
        for (key, value) in task.getattr("partial_kwargs")?.cast::<PyDict>()?.iter() {
            let name = key.extract::<&str>()?;
            if matches!(name, "inlets" | "outlets") {
                if let Some(assets) = data.get_item(name)? {
                    partial.set_item(key, assets)?;
                }
                continue;
            }
            if matches!(
                name,
                "pre_execute" | "post_execute" | "_pre_execute_hook" | "_post_execute_hook"
            ) && value.is_callable()
            {
                partial.set_item(key, hook_source(&value)?)?;
                continue;
            }
            if name == "python_callable" && value.is_callable() {
                partial.set_item("python_callable_name", callable_name(value)?)?;
                continue;
            }
            if callback_flag(&partial, name, &value)? {
                continue;
            }
            if value.is_none() || (name == "executor_config" && !value.is_truthy()?) {
                continue;
            }
            partial.set_item(key, serialized_value(value)?)?;
        }
        data.set_item("partial_kwargs", partial)?;
    } else {
        data.set_item(
            "_needs_expansion",
            task.call_method0("get_needs_expansion")?,
        )?;
        let group = task.getattr("task_group")?;
        if let Some(gate) = group.getattr_opt("gate_task_id")?
            && gate.eq(task.getattr("task_id")?)?
        {
            // The v3 wire identifier is independent of the SDK adapter's module.
            data.set_item("_task_module", "airflow.sdk.definitions._internal.loop")?;
        } else {
            data.set_item("_task_module", task.get_type().getattr("__module__")?)?;
        }
        data.set_item("_operator_name", task.getattr("operator_name")?)?;
        for field in task.getattr("template_fields")?.try_iter()? {
            let name = field?.extract::<String>()?;
            let value = task.getattr(&name)?;
            if !value.is_none() {
                data.set_item(&name, template_field(value, 0)?)?;
            }
        }
    }
    data.update(fields(task, &["downstream_task_ids"])?.as_mapping())?;
    let wrapper = PyDict::new(py);
    wrapper.set_item("__type", "operator")?;
    wrapper.set_item("__var", data)?;
    Ok(wrapper)
}

pub(super) fn task_group<'py>(
    group: &Obj<'py>,
    tasks: &Obj<'py>,
) -> PyResult<Option<Bound<'py, PyDict>>> {
    let children = PyDict::new(group.py());
    for (id, child) in group.getattr("children")?.cast::<PyDict>()?.iter() {
        if tasks.contains(&id)? && tasks.get_item(&id)?.is(&child) {
            children.set_item(&id, ("operator", &id))?;
        } else if taskgroup::is_group(&child)? {
            let Some(nested) = task_group(&child, tasks)? else {
                return Ok(None);
            };
            children.set_item(id, ("taskgroup", nested))?;
        } else {
            return Ok(None);
        }
    }
    let root = fields(
        group,
        &[
            "_group_id",
            "group_display_name",
            "prefix_group_id",
            "tooltip",
            "doc_md",
            "ui_color",
            "ui_fgcolor",
            "upstream_group_ids",
            "downstream_group_ids",
            "upstream_task_ids",
            "downstream_task_ids",
        ],
    )?;
    if taskgroup::is_mapped(group)? {
        root.set_item("is_mapped", true)?;
        root.set_item("expand_input", expansion(group.getattr("_expand_input")?)?)?;
    }
    if group.hasattr("gate_task_id")? {
        root.set_item(
            "loop",
            fields(
                group,
                &[
                    "max_iterations",
                    "has_until",
                    "terminal_task_id",
                    "gate_task_id",
                ],
            )?,
        )?;
    }
    root.set_item("children", children)?;
    Ok(Some(root))
}

// Template values are display metadata. Preserve native JSON values and use
// the provider's textual representation only inside these fields.
fn template_field(value: Obj<'_>, depth: usize) -> PyResult<Obj<'_>> {
    use pyo3::types::{PyFloat, PyInt, PyString, PyTuple};
    let py = value.py();
    if value.is_none()
        || value.is_instance_of::<PyString>()
        || value.is_instance_of::<PyInt>()
        || value.is_instance_of::<PyFloat>()
    {
        return Ok(value);
    }
    if depth >= 256 {
        return Err(pyo3::exceptions::PyRecursionError::new_err(
            "Recursive template value",
        ));
    }
    let normalize = |item| template_field(item, depth + 1);
    if let Ok(dict) = value.cast::<PyDict>() {
        let mut pairs = Vec::with_capacity(dict.len());
        for (key, item) in dict.iter() {
            pairs.push((
                normalize(key)?.str()?.extract::<String>()?,
                normalize(item)?,
            ));
        }
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        let result = PyDict::new(py);
        for (key, item) in pairs {
            result.set_item(key, item)?;
        }
        return Ok(result.into_any());
    }
    if value.is_instance_of::<PyList>() || value.is_instance_of::<PyTuple>() {
        let values = PyList::empty(py);
        for v in value.try_iter()? {
            values.append(normalize(v?)?)?;
        }
        return Ok(values.into_any());
    }
    if value.is_instance_of::<PySet>() || value.is_instance_of::<pyo3::types::PyFrozenSet>() {
        let mut items = Vec::new();
        for v in value.try_iter()? {
            let item = normalize(v?)?;
            let key = (item.get_type().name()?.to_string(), item.str()?.to_string());
            items.push((key, item));
        }
        items.sort_by(|a, b| a.0.cmp(&b.0));
        return Ok(PyList::new(py, items.into_iter().map(|(_, item)| item))?.into_any());
    }
    let ty = value.get_type();
    // Probe without invoking dynamic attributes such as XCom lookups.
    let inspect = py.import("inspect")?;
    let serializer = inspect.call_method1("getattr_static", (&value, "serialize", py.None()))?;
    if serializer.is_callable()
        || serializer.is_instance(&py.import("functools")?.getattr("partialmethod")?)?
    {
        return normalize(value.call_method0("serialize")?);
    }
    let module = ty.getattr("__module__")?.extract::<String>()?;
    if (module.starts_with("kubernetes.") || module.starts_with("kubernetes_asyncio."))
        && inspect
            .call_method1("getattr_static", (&value, "to_dict", py.None()))?
            .is_callable()
    {
        return normalize(value.call_method0("to_dict")?);
    }
    if value.is_callable() {
        let name = match (
            value.getattr_opt("__module__")?,
            value
                .getattr_opt("__qualname__")?
                .or(value.getattr_opt("__name__")?),
        ) {
            (Some(module), Some(name)) => format!("{module}.{name}"),
            _ => qualified(&value)?,
        };
        return Ok(PyString::new(py, &format!("<callable {name}>")).into_any());
    }
    let base = py.import("builtins")?.getattr("object")?;
    for method in ["__str__", "__repr__"] {
        if !ty.getattr(method)?.is(&base.getattr(method)?) {
            return Ok(value.str()?.into_any());
        }
    }
    Ok(PyString::new(py, &format!("<{} object>", qualified(&value)?)).into_any())
}

fn timezone<'py>(obj: &Obj<'py>) -> PyResult<Obj<'py>> {
    encode_zone(obj.getattr("timezone")?)
}

fn encode_zone(zone: Obj<'_>) -> PyResult<Obj<'_>> {
    if zone.is_instance(&zone.py().import("pendulum")?.getattr("FixedTimezone")?)? {
        let offset = zone.getattr("offset")?;
        if offset.eq(0)? {
            return Ok(pyo3::types::PyString::new(zone.py(), "UTC").into_any());
        }
        return Ok(offset);
    }
    Ok(zone.str()?.into_any())
}

pub(super) fn trigger_kwargs<'py>(kwargs: &Bound<'py, PyDict>) -> PyResult<Bound<'py, PyDict>> {
    let args = PyDict::new(kwargs.py());
    for (key, value) in kwargs.iter() {
        if value
            .cast::<PyDict>()
            .is_ok_and(|d| d.contains("__type").unwrap_or(false))
        {
            args.set_item(key, value)?;
        } else {
            args.set_item(key, serialized_value(value)?)?;
        }
    }
    Ok(args)
}

pub(super) fn trigger_hash_input<'py>(kwargs: &Obj<'py>) -> PyResult<Obj<'py>> {
    serialized_value(trigger_kwargs(kwargs.cast::<PyDict>()?)?.into_any())
}

fn asset_condition<'py>(
    asset: &Obj<'py>,
    dependencies: &mut Vec<(String, String, &'static str)>,
) -> PyResult<Option<Bound<'py, PyDict>>> {
    let py = asset.py();
    let sdk = py.import("airflow.sdk.definitions.asset")?;
    let ty = asset.get_type();
    let data = PyDict::new(py);
    if asset.is_instance(&sdk.getattr("Asset")?)? {
        let watchers = PyList::empty(py);
        for watcher in asset.getattr("watchers")?.try_iter()? {
            let watcher = watcher?;
            let trigger = watcher.getattr("trigger")?;
            let (path, kwargs): (String, Bound<PyDict>) =
                trigger.call_method0("serialize")?.extract()?;
            let encoded = PyDict::new(py);
            let args = trigger_kwargs(&kwargs)?;
            encoded.set_item("classpath", path)?;
            encoded.set_item("kwargs", args)?;
            if let Ok(queue) = trigger.getattr("queue")
                && !queue.is_none()
            {
                encoded.set_item("queue", queue)?;
            }
            let entry = fields(&watcher, &["name"])?;
            entry.set_item("trigger", encoded)?;
            watchers.append(entry)?;
        }
        if !watchers.is_empty() {
            data.set_item("watchers", watchers)?;
        }
        let identity = fields(asset, &["name", "uri"])?;
        dependencies.push((
            asset.getattr("name")?.extract()?,
            py.import("json")?
                .call_method1("dumps", (&identity,))?
                .extract()?,
            "asset",
        ));
        data.set_item("__type", "asset")?;
        data.update(identity.as_mapping())?;
        data.update(fields(asset, &["group", "extra"])?.as_mapping())?;
        let ac = asset.getattr("access_control")?;
        if ac.getattr("producer_teams")?.is_truthy()?
            || !ac.getattr("consumer_teams")?.is_none()
            || !ac.getattr("allow_global")?.is_truthy()?
        {
            let access = fields(&ac, &["producer_teams", "allow_global"])?;
            if !ac.getattr("consumer_teams")?.is_none() {
                access.set_item("consumer_teams", ac.getattr("consumer_teams")?)?;
            }
            data.set_item("access_control", access)?;
        }
    } else if asset.is_instance(&sdk.getattr("AssetAlias")?)? {
        data.set_item("__type", "asset_alias")?;
        data.update(fields(asset, &["name", "group"])?.as_mapping())?;
        let name: String = asset.getattr("name")?.extract()?;
        dependencies.push((name.clone(), name, "asset-alias"));
    } else if asset.is_instance(&sdk.getattr("AssetRef")?)? {
        let (field, kind) = if asset.hasattr("name")? {
            ("name", "asset-name-ref")
        } else {
            ("uri", "asset-uri-ref")
        };
        let key: String = asset.getattr(field)?.extract()?;
        data.set_item("__type", "asset_ref")?;
        data.set_item(field, &key)?;
        dependencies.push((key.clone(), key, kind));
    } else {
        let kind = if ty.is(&sdk.getattr("AssetAll")?) {
            "asset_all"
        } else if ty.is(&sdk.getattr("AssetAny")?) {
            "asset_any"
        } else {
            return Ok(None);
        };
        let mut objects = Vec::new();
        for item in asset.getattr("objects")?.try_iter()? {
            let Some(child) = asset_condition(&item?, dependencies)? else {
                return Ok(None);
            };
            objects.push(child);
        }
        data.set_item("__type", kind)?;
        data.set_item("objects", objects)?;
    }
    Ok(Some(data))
}

pub(super) fn registered_timetable<'py>(py: Python<'py>, name: &str) -> PyResult<Obj<'py>> {
    py.import("airflow.plugins_manager")?
        .call_method0("get_timetables_plugins")?
        .cast::<PyDict>()?
        .get_item(name)?
        .ok_or_else(|| {
            pyo3::exceptions::PyValueError::new_err(format!("Unregistered timetable {name}"))
        })
}

pub(super) fn mapper(value: Obj<'_>) -> PyResult<Bound<'_, PyDict>> {
    let py = value.py();
    let path = qualified(&value)?.replace(
        "airflow.sdk.definitions.partition_mappers.",
        "airflow.partition_mappers.",
    );
    let result = PyDict::new(py);
    result.set_item("__type", &path)?;
    let args = PyDict::new(py);
    for key in [
        "max_downstream_keys",
        "delimiter",
        "downstream_key",
        "allowed_keys",
        "input_format",
        "output_format",
        "n",
    ] {
        if value.hasattr(key)? && !value.getattr(key)?.is_none() {
            args.update(fields(&value, &[key])?.as_mapping())?;
        }
    }
    if value.hasattr("_timezone")? {
        args.set_item("timezone", encode_zone(value.getattr("_timezone")?)?)?;
    }
    if value.hasattr("mappers")? {
        let children = PyList::empty(py);
        for child in value.getattr("mappers")?.try_iter()? {
            children.append(mapper(child?)?)?;
        }
        args.set_item("mappers", children)?;
    }
    for key in [
        "upstream_mapper",
        "downstream_mapper",
        "window",
        "wait_policy",
    ] {
        if value.hasattr(key)? {
            args.set_item(key, mapper(value.getattr(key)?)?)?;
        }
    }
    if path.ends_with(".SegmentWindow") {
        args.set_item(
            "segments",
            py.import("builtins")?
                .call_method1("sorted", (value.getattr("_segments")?,))?,
        )?;
    } else if path.contains(".window.") {
        args.update(
            value
                .call_method0("serialize")?
                .cast::<PyDict>()?
                .as_mapping(),
        )?;
    }
    result.set_item("__var", args)?;
    Ok(result)
}

fn timetable<'py>(
    tt: Obj<'py>,
    schedule: &Obj<'py>,
    dependencies: &mut Vec<(String, String, &'static str)>,
) -> PyResult<Option<Bound<'py, PyDict>>> {
    use super::python::sdk::definitions::timetables::{interval, trigger};
    let py = tt.py();
    let ty = tt.get_type();
    let path = super::objects::qualname(ty.as_any())?.extract::<String>()?;
    if tt.is(schedule)
        && !path.starts_with("airflow.sdk.definitions.timetables.")
        && !path.starts_with("airflow.timetables.")
    {
        registered_timetable(py, &path)?;
        let value = PyDict::new(py);
        value.set_item("__type", path)?;
        value.set_item("__var", tt.call_method0("serialize")?)?;
        return Ok(Some(value));
    }
    let args = PyDict::new(py);
    let (module, name) = if schedule.is_none() {
        ("simple", "NullTimetable")
    } else if path.starts_with("airflow.sdk.definitions.timetables.assets.") {
        let name = path.rsplit('.').next().unwrap_or_default();
        if name != "PartitionedAtRuntime" {
            let Some(condition) = asset_condition(&tt.getattr("asset_condition")?, dependencies)?
            else {
                return Ok(None);
            };
            args.set_item("asset_condition", condition)?;
            if name != "AssetAndTimeSchedule" {
                args.set_item("batch_asset_events", tt.getattr("batch_asset_events")?)?;
            }
        }
        if name == "PartitionedAssetTimetable" {
            args.set_item(
                "default_partition_mapper",
                mapper(tt.getattr("default_partition_mapper")?)?,
            )?;
            let config = PyList::empty(py);
            for (key, value) in tt
                .getattr("partition_mapper_config")?
                .cast::<PyDict>()?
                .iter()
            {
                let Some(key) = asset_condition(&key, &mut Vec::new())? else {
                    return Ok(None);
                };
                config.append((key, mapper(value)?))?;
            }
            args.set_item("partition_mapper_config", config)?;
        }
        if matches!(name, "AssetAndTimeSchedule" | "AssetOrTimeSchedule") {
            let inner = tt.getattr("timetable")?;
            let Some(nested) = timetable(inner.clone(), &inner, dependencies)? else {
                return Ok(None);
            };
            args.set_item("timetable", nested)?;
            ("assets", name)
        } else {
            ("simple", name)
        }
    } else if path.ends_with(".EventsTimetable") {
        let mut events = Vec::new();
        for event in tt.getattr("event_dates")?.try_iter()? {
            events.push(event?.call_method0("isoformat")?.extract::<String>()?);
        }
        let description = tt.getattr("description")?.extract::<Option<String>>()?;
        let (summary, description) =
            crate::dag_schedule::event_labels(&events, description.as_deref());
        args.set_item("event_dates", events)?;
        args.set_item("restrict_to_events", tt.getattr("restrict_to_events")?)?;
        args.set_item("description", description)?;
        args.set_item("_summary", summary)?;
        ("events", "EventsTimetable")
    } else if path.ends_with(".MultipleCronTriggerTimetable") {
        let items = tt.getattr("timetables")?;
        let first = items.get_item(0)?;
        let Some(single) = timetable(first.clone(), &first, dependencies)? else {
            return Ok(None);
        };
        args.update(
            single
                .as_any()
                .get_item("__var")?
                .cast::<PyDict>()?
                .as_mapping(),
        )?;
        args.del_item("expression")?;
        let expressions = PyList::empty(py);
        for item in items.try_iter()? {
            expressions.append(item?.getattr("expression")?)?;
        }
        args.set_item("expressions", expressions)?;
        ("trigger", "MultipleCronTriggerTimetable")
    } else if schedule.eq("@once")? {
        ("simple", "OnceTimetable")
    } else if schedule.eq("@continuous")? {
        ("simple", "ContinuousTimetable")
    } else {
        let (module, name, cron) = match ty.name()?.to_str()? {
            "CronPartitionTimetable" => ("trigger", "CronPartitionTimetable", true),
            "CronTriggerTimetable" => ("trigger", "CronTriggerTimetable", true),
            "CronDataIntervalTimetable" => ("interval", "CronDataIntervalTimetable", true),
            "DeltaTriggerTimetable" => ("trigger", "DeltaTriggerTimetable", false),
            "DeltaDataIntervalTimetable" => ("interval", "DeltaDataIntervalTimetable", false),
            _ => return Ok(None),
        };
        let trigger = module == "trigger";
        let sdk = if trigger {
            py.import(trigger::MODULE_PATH)?
        } else {
            py.import(interval::MODULE_PATH)?
        };
        if !ty.is(&sdk.getattr(name)?) {
            return Ok(None);
        }
        if cron {
            args.set_item("expression", tt.getattr("expression")?)?;
            args.set_item("timezone", timezone(&tt)?)?;
            if trigger {
                let value = tt.getattr("run_immediately")?;
                args.set_item(
                    "run_immediately",
                    if value.hasattr("total_seconds")? {
                        value.call_method0("total_seconds")?
                    } else {
                        value
                    },
                )?;
            }
        }
        let partition = name == "CronPartitionTimetable";
        if partition {
            args.update(fields(&tt, &["key_format", "run_offset"])?.as_mapping())?;
        }
        for (key, required) in [("delta", !cron), ("interval", trigger && !partition)] {
            if required {
                let value = tt.getattr(key)?;
                if value.is_instance(&py.import("datetime")?.getattr("timedelta")?)? {
                    args.set_item(key, value.call_method0("total_seconds")?)?;
                } else if value.is_instance(
                    &py.import("dateutil.relativedelta")?
                        .getattr("relativedelta")?,
                )? {
                    let parts = serialized_value(value.clone())?.get_item("__var")?;
                    for absolute in ["hour", "minute", "second", "microsecond"] {
                        let component = value.getattr(absolute)?;
                        if !component.is_none() {
                            parts.set_item(absolute, component)?;
                        }
                    }
                    args.set_item(key, parts)?;
                } else {
                    return Ok(None);
                }
            }
        }
        (module, name)
    };
    let value = PyDict::new(py);
    value.set_item("__type", format!("airflow.timetables.{module}.{name}"))?;
    value.set_item("__var", args)?;
    Ok(Some(value))
}

pub(super) fn prepare(
    scan: &Bound<'_, PyDict>,
    conf: &Obj<'_>,
    refresh: &mut crate::local_dags::BundleRefresh,
) -> PyResult<Vec<Snapshot>> {
    let py = scan.py();
    let json = py.import("json")?;

    let mut snapshots = Vec::new();
    let dags = scan.as_any().get_item("dags")?;
    let sources = scan.as_any().get_item("sources")?;
    let convert = |key: Obj<'_>, dag: Obj<'_>| -> PyResult<Snapshot> {
        if !sources.contains(&key)? {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "Missing DAG source",
            ));
        }
        let mut warnings = Vec::new();
        if let Some(message) = scan
            .as_any()
            .get_item("cycles")?
            .get_item(&key)?
            .extract::<Option<String>>()?
        {
            warnings.push(("task group cycle".to_owned(), message));
        }
        let path = dag.getattr("fileloc")?;
        let by_path = scan.as_any().get_item("warnings")?;
        if let Some(items) = by_path.cast::<PyDict>()?.get_item(&path)? {
            for item in items.try_iter()? {
                let item = item?;
                warnings.push((
                    item.getattr("warning_type")?.extract()?,
                    item.getattr("message")?.extract()?,
                ));
            }
        }
        let source = sources.get_item(&key)?;
        let language = source.getattr("language")?.extract()?;
        let source: String = source.getattr("source_code")?.extract()?;
        let mut tasks = Vec::new();
        let mut products = Vec::new();
        let Some(root) = task_group(&dag.getattr("task_group")?, &dag.getattr("task_dict")?)?
        else {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "Cannot serialize task group",
            ));
        };
        for task in dag.getattr("tasks")?.try_iter()? {
            let task = task?;
            tasks.push(operator(&task, &mut products)?);
        }
        let data = fields(
            &dag,
            &[
                "dag_id",
                "relative_fileloc",
                "catchup",
                "description",
                "doc_md",
                "disable_bundle_versioning",
                "is_paused_upon_creation",
                "max_active_runs",
                "max_active_tasks",
                "max_consecutive_failed_dag_runs",
                "fail_fast",
                "render_template_as_native_obj",
                "edge_info",
            ],
        )?;
        let defaults = dag.getattr("default_args")?;
        if defaults.is_truthy()? {
            let normalized = PyDict::new(py);
            for (field, value) in defaults.cast::<PyDict>()?.iter() {
                let name = field.extract::<&str>()?;
                if !callback_flag(&normalized, name, &value)? {
                    if matches!(name, "pre_execute" | "post_execute") && value.is_callable() {
                        normalized.set_item(field, hook_source(&value)?)?;
                    } else {
                        normalized.set_item(field, value)?;
                    }
                }
            }
            data.set_item("default_args", serialized_value(normalized.into_any())?)?;
        }
        for name in ["tags", "owner_links"] {
            if dag.getattr(name)?.is_truthy()? {
                data.update(fields(&dag, &[name])?.as_mapping())?;
            }
        }
        let display = dag.getattr("dag_display_name")?;
        if !display.eq(&key)? {
            data.set_item("dag_display_name", display)?;
        }
        data.set_item("timezone", timezone(&dag)?)?;
        data.set_item("task_group", root)?;
        data.set_item("tasks", tasks)?;
        data.set_item(
            "_processor_dags_folder",
            conf.call_method1("get", ("core", "dags_folder"))?,
        )?;
        for name in ["start_date", "end_date"] {
            let date = dag.getattr(name)?;
            if !date.is_none() {
                data.set_item(name, date.call_method0("timestamp")?)?;
            }
        }
        let mut dependencies = Vec::new();
        let Some(timetable) = timetable(
            dag.getattr("timetable")?,
            &dag.getattr("schedule")?,
            &mut dependencies,
        )?
        else {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "Cannot serialize timetable",
            ));
        };
        let mut tt = dag.getattr("timetable")?;
        let mut wire = timetable.clone().into_any();
        if matches!(
            wire.get_item("__type")?.extract::<&str>()?,
            "airflow.timetables.assets.AssetAndTimeSchedule"
                | "airflow.timetables.assets.AssetOrTimeSchedule"
        ) {
            wire = wire.get_item("__var")?.get_item("timetable")?;
            tt = tt.getattr("timetable")?;
        }
        let custom =
            if crate::scheduler::is_core_scheduling_class(wire.get_item("__type")?.extract()?) {
                None
            } else {
                let mut custom = crate::dag_schedule::Schedule::plugin(
                    tt.getattr("type_name")?.extract()?,
                    tt.getattr("summary")?.extract()?,
                    tt.getattr("description")?.extract()?,
                    tt.getattr("periodic")?.extract()?,
                );
                custom.partitioned = tt.getattr("partitioned")?.extract()?;
                custom.gated = tt.getattr("asset_gated")?.extract()?;
                let info: String = json
                    .call_method1("dumps", (tt.getattr("partition_mapper_info")?,))?
                    .extract()?;
                custom.mappers = serde_json::from_str(&info).map_err(|_| {
                    pyo3::exceptions::PyValueError::new_err("Invalid partition mapper metadata")
                })?;
                Some(custom)
            };
        data.set_item("timetable", timetable)?;
        data.set_item("params", params(&dag)?)?;
        for name in ["has_on_success_callback", "has_on_failure_callback"] {
            if dag.getattr(name)?.is_truthy()? {
                data.set_item(name, true)?;
            }
        }
        let id = key.extract::<String>()?;
        let mut links = Vec::new();
        for (label, dependency, kind) in dependencies {
            links.push((kind, id.as_str(), label, kind, dependency));
        }
        products.sort();
        products.dedup();
        for (label, dependency, kind) in products {
            links.push((id.as_str(), kind, label, kind, dependency));
        }
        links.sort();
        let mut edges = Vec::new();
        for (source, target, label, kind, id) in links {
            let edge = PyDict::new(py);
            edge.set_item("source", source)?;
            edge.set_item("target", target)?;
            edge.set_item("label", label)?;
            edge.set_item("dependency_type", kind)?;
            edge.set_item("dependency_id", id)?;
            edges.push(edge);
        }
        data.set_item("dag_dependencies", edges)?;
        let timeout = dag.getattr("dagrun_timeout")?;
        if !timeout.is_none() {
            data.set_item("dagrun_timeout", timeout.call_method0("total_seconds")?)?;
        }
        let access = dag.getattr("access_control")?;
        if !access.is_none() {
            data.set_item("access_control", serialized_value(access)?)?;
        }
        let runs = dag.getattr("allowed_run_types")?;
        data.set_item(
            "allowed_run_types",
            if runs.is_truthy()? {
                py.import("builtins")?.call_method1("sorted", (runs,))?
            } else {
                py.None().into_bound(py)
            },
        )?;
        let alerts = PyList::empty(py);
        if active(&dag, &["deadline"])? {
            for alert in dag.getattr("deadline")?.try_iter()? {
                alerts.append(deadline(&alert?)?)?;
            }
        }
        data.set_item("deadline", (!alerts.is_empty()).then_some(alerts))?;
        let payload = PyDict::new(py);
        payload.set_item("__version", 3)?;
        payload.set_item("dag", &data)?;
        data.update(fields(&dag, &["fileloc", "bundle_name"])?.as_mapping())?;
        let encoded = json
            .call_method1("dumps", (&payload,))?
            .extract::<String>()?;
        let paused = match dag
            .getattr("is_paused_upon_creation")?
            .extract::<Option<bool>>()?
        {
            Some(value) => value,
            None => conf
                .call_method1("getboolean", ("core", "dags_are_paused_at_creation"))?
                .extract()?,
        };
        let (encoded, mut owner) = crate::dag_store::compact(&encoded)?;
        if owner.is_empty() {
            owner = conf
                .call_method1("get", ("operators", "default_owner"))?
                .extract()?;
        }
        Ok(Snapshot {
            parse_duration: scan
                .as_any()
                .get_item("durations")?
                .get_item(path)?
                .extract()?,
            id: key.extract()?,
            bundle: dag.getattr("bundle_name")?.extract()?,
            owner,
            paused,
            custom,
            hash: String::new(),
            language,
            warnings,
            source_hash: digest(py, &source)?,
            source,
            data: encoded,
        })
    };
    for (key, dag) in dags.cast::<PyDict>()?.iter() {
        match convert(key.clone(), dag.clone()) {
            Ok(snapshot) => snapshots.push(snapshot),
            Err(err) if err.is_instance_of::<pyo3::exceptions::PyException>(py) => {
                let path = dag.getattr("relative_fileloc")?.extract::<String>()?;
                let file = (refresh.name.clone(), path);
                refresh.files.parsed.insert(file.clone());
                refresh
                    .files
                    .errors
                    .insert(file, format!("Cannot serialize DAG {key}: {err}"));
            }
            Err(err) => return Err(err),
        }
    }
    Ok(snapshots)
}

pub(super) fn dag_hash(
    py: Python<'_>,
    canonical: String,
) -> Result<String, crate::dag_test::Error> {
    let hash = || -> PyResult<String> {
        let json = py.import("json")?;
        let sorted = PyDict::new(py);
        sorted.set_item("sort_keys", true)?;
        let normalized = json.call_method1("loads", (canonical,))?;
        digest(
            py,
            &json
                .call_method("dumps", (normalized,), Some(&sorted))?
                .extract::<String>()?,
        )
    };
    hash().map_err(|err| crate::dag_test::Error::Unsupported(err.to_string()))
}

fn restored_param(inner: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = inner.py();
    let kwargs = PyDict::new(py);
    for field in ["description", "schema", "source"] {
        kwargs.set_item(field, restored_value(inner.get_item(field)?)?)?;
    }
    py.import("airflow.sdk.definitions.param")?
        .getattr("Param")?
        .call(
            (restored_value(inner.get_item("default")?)?,),
            Some(&kwargs),
        )
}

// Unwrap only v3 value nodes. Keys in a user dictionary are never type tags.
// A stored watcher describes a trigger. Do not import its class or construct a live trigger.
fn restored_deadline(data: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = data.py();
    let sdk = py.import("airflow.sdk.definitions.deadline")?;
    let invalid = || pyo3::exceptions::PyValueError::new_err("Invalid stored deadline alert");
    let reference = data.get_item("reference")?;
    let kind = reference.get_item("reference_type")?;
    let class = match kind.extract::<&str>()? {
        name @ ("DagRunLogicalDateDeadline"
        | "DagRunQueuedAtDeadline"
        | "FixedDatetimeDeadline"
        | "AverageRuntimeDeadline") => sdk.getattr(name)?,
        _ => py
            .import("airflow.plugins_manager")?
            .call_method0("get_deadline_references_plugins")?
            .cast::<PyDict>()?
            .get_item(reference.get_item("__class_path")?)?
            .ok_or_else(invalid)?,
    };
    let reference = class.call_method1("deserialize_reference", (reference,))?;
    let interval = data.get_item("interval")?;
    let value = interval.get_item("__data__")?;
    let interval = match interval.get_item("__classname__")?.extract::<&str>()? {
        "datetime.timedelta" => py
            .import("datetime")?
            .call_method1("timedelta", (0, value))?,
        "airflow.sdk.definitions.deadline.VariableInterval" => sdk.call_method1(
            "VariableInterval",
            (value.get_item("key")?.extract::<String>()?,),
        )?,
        _ => return Err(invalid()),
    };
    // The callback runner decodes kwargs. Keep the SDK serde envelope intact here.
    let callback = data.get_item("callback")?;
    let name = match callback.get_item("__classname__")?.extract::<&str>()? {
        "airflow.sdk.definitions.callback.SyncCallback" => "SyncCallback",
        "airflow.sdk.definitions.callback.AsyncCallback" => "AsyncCallback",
        _ => return Err(invalid()),
    };
    let fields = callback.get_item("__data__")?;
    let callback = sdk
        .getattr(name)?
        .call_method1("deserialize", (fields, callback.get_item("__version__")?))?;
    sdk.call_method1(
        "DeadlineAlert",
        (reference, interval, callback, data.get_item("name")?),
    )
}

fn restored_watcher(watcher: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = watcher.py();
    let trigger = watcher.get_item("trigger")?;
    let kwargs = trigger.get_item("kwargs")?;
    for (key, value) in kwargs.cast::<PyDict>()?.iter() {
        if value.is_instance_of::<PyDict>()
            && value.contains("__type")?
            && value.contains("__var")?
        {
            kwargs.set_item(key, restored_value(value)?)?;
        }
    }
    let record = PyDict::new(py);
    record.set_item("name", watcher.get_item("name")?)?;
    record.set_item("trigger", trigger)?;
    py.import("types")?
        .call_method("SimpleNamespace", (), Some(&record))
}

fn restored_value(value: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = value.py();
    if value.is_instance_of::<PyList>() {
        let list = PyList::empty(py);
        for item in value.try_iter()? {
            list.append(restored_value(item?)?)?;
        }
        return Ok(list.into_any());
    }
    if !value.is_instance_of::<PyDict>() {
        return Ok(value);
    }
    // Resources.to_dict() is already a plain record in the v3 wire format.
    if !value.contains("__type")? && !value.contains("__var")? {
        return Ok(value);
    }
    let kind = value.get_item("__type")?.extract::<String>()?;
    let inner = value.get_item("__var")?;
    match kind.as_str() {
        "dict" => {
            let result = PyDict::new(py);
            for (k, v) in inner.cast::<PyDict>()?.iter() {
                result.set_item(k, restored_value(v)?)?;
            }
            Ok(result.into_any())
        }
        "tuple" | "set" => py
            .import("builtins")?
            .call_method1(kind.as_str(), (restored_value(inner)?,)),
        "timedelta" => py.import("datetime")?.call_method1("timedelta", (0, inner)),
        "datetime" => py
            .import("pendulum")?
            .call_method1("from_timestamp", (inner,)),
        "timezone" => py.import("pendulum")?.call_method1("timezone", (inner,)),
        "relativedelta" => {
            let args = inner.cast::<PyDict>()?.copy()?;
            let module = py.import("dateutil.relativedelta")?;
            if let Some(day) = args.get_item("weekday")? {
                let weekday = module.getattr("weekday")?.call1(pyo3::types::PyTuple::new(
                    py,
                    day.try_iter()?.collect::<PyResult<Vec<_>>>()?,
                )?)?;
                args.set_item("weekday", weekday)?;
            }
            module.getattr("relativedelta")?.call((), Some(&args))
        }
        "arg_not_set" => py
            .import("airflow.sdk.definitions.param")?
            .getattr("NOTSET"),
        "operator" => {
            // Restore a detached SDK task without importing classes from DAG metadata.
            let base = py
                .import("airflow.sdk.bases.operator")?
                .getattr("BaseOperator")?;
            let names = base
                .getattr("__init__")?
                .getattr("_BaseOperatorMeta__param_names")?;
            let kwargs = PyDict::new(py);
            for (key, value) in inner.cast::<PyDict>()?.iter() {
                let name = key.extract::<&str>()?;
                let name = match name {
                    "_task_display_name" => "task_display_name",
                    "_logger_name" => "logger_name",
                    other => other,
                };
                if !names.contains(name)? {
                    continue;
                }
                let decoded = match name {
                    "resources" => py
                        .get_type::<crate::compat::operator_resources::Resources>()
                        .call_method1("from_dict", (value,))?,
                    "retry_delay" | "max_retry_delay" | "execution_timeout" => py
                        .import("datetime")?
                        .call_method1("timedelta", (0, value))?,
                    "start_date" | "end_date" => py
                        .import("pendulum")?
                        .call_method1("from_timestamp", (value,))?,
                    "params" => {
                        let params = PyDict::new(py);
                        for entry in value.try_iter()? {
                            let entry = entry?;
                            params.set_item(
                                entry.get_item(0)?,
                                restored_param(entry.get_item(1)?)?,
                            )?;
                        }
                        params.into_any()
                    }
                    _ => restored_value(value)?,
                };
                kwargs.set_item(name, decoded)?;
            }
            let task = base.call((), Some(&kwargs))?;
            if let Some(ids) = inner.cast::<PyDict>()?.get_item("downstream_task_ids")? {
                task.getattr("downstream_task_ids")?
                    .call_method1("update", (ids,))?;
            }
            Ok(task)
        }
        "deadline_alert" => restored_deadline(inner),
        "param" => restored_param(inner),
        "k8s.V1Pod" => {
            // A provider that supplies a pod also supplies its client.
            let client = py
                .import("sys")?
                .getattr("modules")?
                .get_item("kubernetes.client")?;
            let api = client
                .getattr("ApiClient")?
                .call1((client.getattr("Configuration")?.call0()?,))?;
            let deserialize = api.getattr("deserialize")?;
            let data = py.import("json")?.call_method1("dumps", (inner,))?;
            // Newer Kubernetes clients accept JSON text and its media type directly.
            let parameters = py
                .import("inspect")?
                .call_method1("signature", (&deserialize,))?
                .getattr("parameters")?;
            if parameters.contains("content_type")? {
                deserialize.call1((data, "V1Pod", "application/json"))
            } else {
                let response = py.import("types")?.getattr("SimpleNamespace")?.call0()?;
                response.setattr("data", data)?;
                deserialize.call1((response, "V1Pod"))
            }
        }
        "airflow_exc_ser" => {
            let exc = restored_value(inner)?;
            let name = exc.get_item("exc_cls_name")?.extract::<String>()?;
            let invalid =
                || pyo3::exceptions::PyValueError::new_err("Unknown stored Airflow exception");
            let (path, symbol) = name.rsplit_once('.').ok_or_else(invalid)?;
            let modules = py.import("sys")?.getattr("modules")?;
            let module = modules
                .cast::<PyDict>()?
                .get_item(path)?
                .ok_or_else(invalid)?;
            let class = module
                .cast::<PyModule>()?
                .dict()
                .get_item(symbol)?
                .ok_or_else(invalid)?;
            let base = py
                .import("airflow.exceptions")?
                .getattr("AirflowException")?;
            if !class.cast::<pyo3::types::PyType>()?.is_subclass(&base)? {
                return Err(invalid());
            }
            class.call(
                exc.get_item("args")?.cast::<pyo3::types::PyTuple>()?,
                Some(exc.get_item("kwargs")?.cast::<PyDict>()?),
            )
        }
        "asset_all" | "asset_any" => {
            let class = if kind == "asset_all" {
                "AssetAll"
            } else {
                "AssetAny"
            };
            let children = PyList::empty(py);
            for child in inner.get_item("objects")?.try_iter()? {
                let fields = child?.cast::<PyDict>()?.copy()?;
                let wrapper = PyDict::new(py);
                wrapper.set_item("__type", fields.call_method1("pop", ("__type",))?)?;
                wrapper.set_item("__var", fields)?;
                children.append(restored_value(wrapper.into_any())?)?;
            }
            py.import("airflow.sdk.definitions.asset")?
                .getattr(class)?
                .call1(pyo3::types::PyTuple::new(py, children.iter())?)
        }
        "asset_alias" => py
            .import("airflow.sdk.definitions.asset")?
            .getattr("AssetAlias")?
            .call((), Some(inner.cast::<PyDict>()?)),
        "asset_ref" => py
            .import("airflow.sdk.definitions.asset")?
            .getattr("Asset")?
            .call_method("ref", (), Some(inner.cast::<PyDict>()?)),
        "asset" => {
            let args = inner.cast::<PyDict>()?.copy()?;
            if let Some(watchers) = args.get_item("watchers")? {
                let records = PyList::empty(py);
                for watcher in watchers.try_iter()? {
                    records.append(restored_watcher(watcher?)?)?;
                }
                args.set_item("watchers", records)?;
            }
            py.import("airflow.sdk.definitions.asset")?
                .getattr("Asset")?
                .call((), Some(&args))
        }
        "base_exc_ser" => {
            let exc = restored_value(inner)?;
            let class = match exc.get_item("exc_cls_name")?.extract::<String>()?.as_str() {
                "KeyError" => py.get_type::<pyo3::exceptions::PyKeyError>(),
                "AttributeError" => py.get_type::<pyo3::exceptions::PyAttributeError>(),
                _ => {
                    return Err(pyo3::exceptions::PyValueError::new_err(
                        "Unsupported stored exception",
                    ));
                }
            };
            class.call1((exc.get_item("args")?.get_item(0)?,))
        }
        _ => Err(pyo3::exceptions::PyValueError::new_err(format!(
            "Unsupported executor configuration value {kind}"
        ))),
    }
}

pub(crate) fn executor_config(py: Python<'_>, encoded: &serde_json::Value) -> PyResult<Vec<u8>> {
    let raw = py
        .import("json")?
        .call_method1("loads", (encoded.to_string(),))?;
    let config = restored_value(raw)?;
    py.import("pickle")?
        .call_method1("dumps", (config, 5))?
        .extract()
}
