use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{IntoPyDict, PyBool, PyDict, PyFloat, PyInt, PyString, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.deadline";
const REFERENCE_TYPE_FIELD: &str = "reference_type";
const DEFAULT_LIMIT: i32 = 10;
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

type Object<'py> = Bound<'py, PyAny>;

#[pyfunction]
fn reference_name<'py>(reference: &Object<'py>) -> PyResult<Object<'py>> {
    reference.get_type().getattr("__name__")
}

#[pyfunction]
fn serialize_reference<'py>(reference: &Object<'py>) -> PyResult<Bound<'py, PyDict>> {
    let data = PyDict::new(reference.py());
    data.set_item(REFERENCE_TYPE_FIELD, reference.getattr("reference_name")?)?;
    Ok(data)
}

#[pyfunction]
fn deserialize_reference<'py>(
    cls: &Object<'py>,
    reference_data: &Object<'py>,
) -> PyResult<Object<'py>> {
    let _ = reference_data;
    cls.call0()
}

#[pyfunction]
fn reference_eq<'py>(reference: &Object<'py>, other: &Object<'py>) -> PyResult<Object<'py>> {
    let py = reference.py();
    if !other.is_instance(&module(py)?.getattr("BaseDeadlineReference")?)? {
        return Ok(py.NotImplemented().into_bound(py));
    }
    let equal = reference
        .call_method0("serialize_reference")?
        .eq(other.call_method0("serialize_reference")?)?;
    Ok(PyBool::new(py, equal).to_owned().into_any())
}

#[pyfunction]
fn reference_hash(reference: &Object<'_>) -> PyResult<isize> {
    reference
        .py()
        .import("builtins")?
        .getattr("frozenset")?
        .call1((reference
            .call_method0("serialize_reference")?
            .call_method0("items")?,))?
        .hash()
}

#[pyfunction]
fn serialize_fixed<'py>(reference: &Object<'py>) -> PyResult<Bound<'py, PyDict>> {
    let data = serialize_reference(reference)?;
    data.set_item(
        "datetime",
        reference.getattr("_datetime")?.call_method0("timestamp")?,
    )?;
    Ok(data)
}

#[pyfunction]
fn deserialize_fixed<'py>(
    cls: &Object<'py>,
    reference_data: &Object<'py>,
) -> PyResult<Object<'py>> {
    let py = cls.py();
    let datetime = py.import("pendulum")?.call_method1(
        "from_timestamp",
        (reference_data.get_item("datetime")?, "UTC"),
    )?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("_datetime", datetime)?;
    cls.call((), Some(&kwargs))
}

fn validate_min_runs(min_runs: &Object<'_>) -> PyResult<()> {
    if min_runs.lt(1)? {
        return Err(PyValueError::new_err("min_runs must be at least 1"));
    }
    Ok(())
}

#[pyfunction]
fn init_average(reference: &Object<'_>) -> PyResult<()> {
    let mut min_runs = reference.getattr("min_runs")?;
    if min_runs.is_none() {
        min_runs = reference.getattr("max_runs")?;
        reference.setattr("min_runs", &min_runs)?;
    }
    validate_min_runs(&min_runs)
}

#[pyfunction]
fn serialize_average<'py>(reference: &Object<'py>) -> PyResult<Bound<'py, PyDict>> {
    let data = serialize_reference(reference)?;
    for field in ["max_runs", "min_runs"] {
        data.set_item(field, reference.getattr(field)?)?;
    }
    Ok(data)
}

#[pyfunction]
fn deserialize_average<'py>(
    cls: &Object<'py>,
    reference_data: &Object<'py>,
) -> PyResult<Object<'py>> {
    let max_runs =
        reference_data.call_method1("get", ("max_runs", cls.getattr("DEFAULT_LIMIT")?))?;
    let min_runs = reference_data.call_method1("get", ("min_runs", &max_runs))?;
    validate_min_runs(&min_runs)?;
    let kwargs = PyDict::new(cls.py());
    kwargs.set_item("max_runs", max_runs)?;
    kwargs.set_item("min_runs", min_runs)?;
    cls.call((), Some(&kwargs))
}

// The omitted argument defaults to zero, whereas explicit None is forwarded.
fn supplied_max_runs<'py>(value: &Object<'py>) -> PyResult<Option<Object<'py>>> {
    Ok(Some(value.clone()))
}

#[pyfunction(signature = (cls, max_runs=None, min_runs=None), text_signature = "(cls, max_runs=0, min_runs=None)")]
fn average_runtime<'py>(
    cls: &Object<'py>,
    #[pyo3(from_py_with = supplied_max_runs)] max_runs: Option<Object<'py>>,
    min_runs: Option<&Object<'py>>,
) -> PyResult<Object<'py>> {
    let py = cls.py();
    let average = module(py)?.getattr("AverageRuntimeDeadline")?;
    let max_runs = match max_runs {
        Some(value) if !value.eq(0)? => value,
        _ => average.getattr("DEFAULT_LIMIT")?,
    };
    average.call1((&max_runs, min_runs.unwrap_or(&max_runs)))
}

#[pyfunction]
fn fixed_datetime<'py>(cls: &Object<'py>, dt: &Object<'py>) -> PyResult<Object<'py>> {
    module(cls.py())?
        .getattr("FixedDatetimeDeadline")?
        .call1((dt,))
}

#[pyfunction(signature = (cls, reference_class, deadline_reference_type=None))]
fn register_custom_reference<'py>(
    cls: &Object<'py>,
    reference_class: &Object<'py>,
    deadline_reference_type: Option<&Object<'py>>,
) -> PyResult<Object<'py>> {
    let py = cls.py();
    let types = cls.getattr("TYPES")?;
    let created = types.getattr("DAGRUN_CREATED")?;
    let category = deadline_reference_type.unwrap_or(&created);
    let issubclass = py.import("builtins")?.getattr("issubclass")?;
    if !issubclass
        .call1((
            reference_class,
            module(py)?.getattr("BaseDeadlineReference")?,
        ))?
        .is_truthy()?
    {
        // A plugin inheriting the legacy base has already loaded Core.
        let core = py
            .import("sys")?
            .getattr("modules")?
            .call_method1("get", ("airflow.models.deadline",))?;
        if core.is_none()
            || !issubclass
                .call1((
                    reference_class,
                    core.getattr("ReferenceModels")?
                        .getattr("BaseDeadlineReference")?,
                ))?
                .is_truthy()?
        {
            return Err(PyValueError::new_err(format!(
                "{} must inherit from BaseDeadlineReference",
                reference_class.getattr("__name__")?.str()?
            )));
        }
    }

    let name = reference_class.getattr("__name__")?;
    let reference = reference_class.call0().map_err(|error| {
        if !error.is_instance_of::<PyTypeError>(py) {
            return error;
        }
        let wrapped = PyTypeError::new_err(format!(
            "{name} must be constructible with no arguments in order to be registered as a deadline reference. \
             If it takes parameters, decorate it with @dataclass and give every field a default value. Original error: {}",
            error.value(py)
        ));
        wrapped.set_cause(py, Some(error));
        wrapped
    })?;
    cls.setattr(name.cast::<PyString>()?, reference)?;
    module(py)?
        .getattr("logger")?
        .call_method1("info", ("Registered DeadlineReference %s", &name))?;
    let field = if category.is(types.getattr("DAGRUN_CREATED")?) {
        "DAGRUN_CREATED"
    } else if category.is(types.getattr("DAGRUN_QUEUED")?) {
        "DAGRUN_QUEUED"
    } else {
        return Err(PyValueError::new_err(format!(
            "Invalid deadline reference type {}; must be a valid DeadlineReference.TYPES option.",
            category.str()?
        )));
    };
    types.setattr(field, category.add(PyTuple::new(py, [reference_class])?)?)?;
    types.setattr(
        "DAGRUN",
        types
            .getattr("DAGRUN_CREATED")?
            .add(types.getattr("DAGRUN_QUEUED")?)?,
    )?;
    Ok(reference_class.clone())
}

#[pyfunction]
fn decorate_reference<'py>(
    deadline_reference_type: &Object<'py>,
    reference_class: &Object<'py>,
) -> PyResult<Object<'py>> {
    module(reference_class.py())?
        .getattr("DeadlineReference")?
        .call_method1(
            "register_custom_reference",
            (reference_class, deadline_reference_type),
        )?;
    Ok(reference_class.clone())
}

/// Register a custom reference for DAG authoring, optionally selecting its evaluation category.
///
/// Its Airflow plugin must also list the class in `deadline_references` for deserialization.
#[pyfunction(signature = (deadline_reference_type=None))]
fn deadline_reference<'py>(
    py: Python<'py>,
    deadline_reference_type: Option<&Object<'py>>,
) -> PyResult<Object<'py>> {
    let none = py.None().into_bound(py);
    let category = deadline_reference_type.unwrap_or(&none);
    if category.is_instance_of::<PyType>() {
        return module(py)?
            .getattr("DeadlineReference")?
            .call_method1("register_custom_reference", (category,));
    }
    py.import("functools")?.call_method1(
        "partial",
        (wrap_pyfunction!(decorate_reference, py)?, category),
    )
}

fn timedelta_seconds<'py>(seconds: &Object<'py>) -> PyResult<Object<'py>> {
    let py = seconds.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("seconds", seconds)?;
    module(py)?.getattr("timedelta")?.call((), Some(&kwargs))
}

fn warn(py: Python<'_>, message: &str) -> PyResult<()> {
    let kwargs = PyDict::new(py);
    // Skip the partialmethod frame so the warning names the caller.
    kwargs.set_item("stacklevel", 2)?;
    py.import("warnings")?.call_method(
        "warn",
        (message, module(py)?.getattr("RemovedInAirflow4Warning")?),
        Some(&kwargs),
    )?;
    Ok(())
}

#[pyfunction(signature = (alert, reference, interval, callback, name=None))]
fn init_alert(
    alert: &Object<'_>,
    reference: &Object<'_>,
    interval: &Object<'_>,
    callback: &Object<'_>,
    name: Option<&Object<'_>>,
) -> PyResult<()> {
    let py = alert.py();
    let module = module(py)?;
    let timedelta = module.getattr("timedelta")?;
    let interval = if (interval.is_instance_of::<PyInt>() || interval.is_instance_of::<PyFloat>())
        && !interval.is_instance_of::<PyBool>()
    {
        warn(
            py,
            &format!(
                "Passing a number as a deadline interval is deprecated and will be removed in a future release. Pass timedelta(seconds={}) instead.",
                interval.str()?
            ),
        )?;
        timedelta_seconds(interval)?
    } else if interval.is_instance(&timedelta)? {
        timedelta_seconds(&interval.call_method0("total_seconds")?)?
    } else if interval.is_instance(&module.getattr("VariableInterval")?)? {
        interval.clone()
    } else {
        return Err(PyValueError::new_err(format!(
            "Interval must be a `timedelta` or a `VariableInterval`, received {}.",
            interval.get_type().name()?
        )));
    };
    if !module
        .getattr("DEADLINE_CALLBACK_TYPES")?
        .contains(callback.get_type())?
    {
        return Err(PyValueError::new_err(format!(
            "Callbacks must be `AsyncCallback` or `SyncCallback`, received {}.",
            callback.get_type().name()?
        )));
    }
    alert.setattr("callback", callback)?;
    alert.setattr("reference", reference)?;
    alert.setattr("interval", interval)?;
    alert.setattr("name", name)
}

#[pyfunction]
fn alert_eq<'py>(alert: &Object<'py>, other: &Object<'py>) -> PyResult<Object<'py>> {
    let py = alert.py();
    if !other.is_instance(&module(py)?.getattr("DeadlineAlert")?)? {
        return Ok(py.NotImplemented().into_bound(py));
    }
    let equal = alert
        .getattr("reference")?
        .is_instance(other.getattr("reference")?.get_type().as_any())?
        && alert.getattr("interval")?.eq(other.getattr("interval")?)?
        && alert.getattr("callback")?.eq(other.getattr("callback")?)?;
    Ok(PyBool::new(py, equal).to_owned().into_any())
}

#[pyfunction]
fn alert_hash(alert: &Object<'_>) -> PyResult<isize> {
    PyTuple::new(
        alert.py(),
        [
            alert.getattr("reference")?.get_type().getattr("__name__")?,
            alert.getattr("interval")?,
            alert.getattr("callback")?,
        ],
    )?
    .hash()
}

// Preserve the dictionary state written by stock Airflow for slotted intervals.
#[pyfunction]
fn interval_state<'py>(interval: &Object<'py>) -> PyResult<Bound<'py, PyDict>> {
    [("key", interval.getattr("key")?)].into_py_dict(interval.py())
}

#[pyfunction]
fn restore_interval(interval: &Object<'_>, state: &Object<'_>) -> PyResult<()> {
    interval
        .py()
        .import("builtins")?
        .getattr("object")?
        .call_method1("__setattr__", (interval, "key", state.get_item("key")?))?;
    Ok(())
}

#[pyfunction]
fn resolve<'py>(interval: &Object<'py>) -> PyResult<Object<'py>> {
    let py = interval.py();
    warn(
        py,
        "VariableInterval.resolve() is deprecated and will be removed in a future release. Deadline interval resolution is handled internally during deadline evaluation.",
    )?;
    let module = module(py)?;
    let key = interval.getattr("key")?;
    let runtime_error = module.getattr("AirflowRuntimeError")?;
    // Resolve through the active SDK module even if Variable was imported before activation.
    let variable = py
        .import("airflow.sdk.definitions.variable")?
        .getattr("Variable")?;
    let value = match variable.call_method1("get", (&key,)) {
        Err(error) if error.matches(py, &runtime_error)? => {
            let wrapped =
                PyValueError::new_err(format!("VariableInterval '{}' not found", key.str()?));
            wrapped.set_cause(py, Some(error));
            return Err(wrapped);
        }
        result => result?,
    };
    let seconds = match py.get_type::<PyInt>().call1((&value,)) {
        Err(error)
            if error.is_instance_of::<PyTypeError>(py)
                || error.is_instance_of::<PyValueError>(py) =>
        {
            let wrapped = PyValueError::new_err(format!(
                "VariableInterval '{}' must be an integer (seconds), got: {}",
                key.str()?,
                value.repr()?
            ));
            wrapped.set_cause(py, Some(error));
            return Err(wrapped);
        }
        result => result?,
    };
    timedelta_seconds(&seconds)
}

fn namespace<'py>(py: Python<'py>, doc: &str) -> PyResult<Bound<'py, PyDict>> {
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item("__doc__", doc)?;
    Ok(ns)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let class = py.get_type::<PyType>();
    let abc = py.import("abc")?;
    let builtins = py.import("builtins")?;
    let property = builtins.getattr("property")?;
    let classmethod = builtins.getattr("classmethod")?;
    let partialmethod = py.import("functools")?.getattr("partialmethod")?;
    let dataclass = py.import("dataclasses")?.getattr("dataclass")?;
    let no_bases = PyTuple::empty(py);

    let callback_module = py.import("airflow.sdk.definitions.callback")?;
    for name in ["DEADLINE_CALLBACK_TYPES", "AsyncCallback", "SyncCallback"] {
        module.add(name, callback_module.getattr(name)?)?;
    }
    let datetime = py.import("datetime")?;
    for name in ["datetime", "timedelta"] {
        module.add(name, datetime.getattr(name)?)?;
    }
    let exceptions = py.import("airflow.sdk.exceptions")?;
    for name in ["AirflowRuntimeError", "RemovedInAirflow4Warning"] {
        module.add(name, exceptions.getattr(name)?)?;
    }
    module.add(
        "Variable",
        py.import("airflow.sdk.definitions.variable")?
            .getattr("Variable")?,
    )?;
    module.add(
        "logger",
        py.import("logging")?
            .call_method1("getLogger", (MODULE_PATH,))?,
    )?;
    module.add("REFERENCE_TYPE_FIELD", REFERENCE_TYPE_FIELD)?;

    let base = namespace(
        py,
        "Base class for custom deadline references registered by an Airflow plugin.",
    )?;
    base.set_item(
        "reference_name",
        property.call1((wrap_pyfunction!(reference_name, module)?,))?,
    )?;
    base.set_item(
        "deserialize_reference",
        classmethod.call1((wrap_pyfunction!(deserialize_reference, module)?,))?,
    )?;
    for (name, function) in [
        (
            "serialize_reference",
            wrap_pyfunction!(serialize_reference, module)?,
        ),
        ("__eq__", wrap_pyfunction!(reference_eq, module)?),
        ("__hash__", wrap_pyfunction!(reference_hash, module)?),
    ] {
        base.set_item(name, partialmethod.call1((function,))?)?;
    }
    let base = abc.getattr("ABCMeta")?.call1((
        "BaseDeadlineReference",
        PyTuple::new(py, [abc.getattr("ABC")?])?,
        base,
    ))?;
    module.add("BaseDeadlineReference", &base)?;
    module.add("DeadlineReferenceType", &base)?;
    module.add(
        "DeadlineReferenceTypes",
        py.get_type::<PyTuple>().get_item(PyTuple::new(
            py,
            [class.get_item(&base)?, builtins.getattr("Ellipsis")?],
        )?)?,
    )?;
    let bases = PyTuple::new(py, [&base])?;

    let logical = class.call1((
        "DagRunLogicalDateDeadline",
        &bases,
        namespace(py, "Use the DagRun logical date.")?,
    ))?;
    module.add("DagRunLogicalDateDeadline", &logical)?;
    let queued = class.call1((
        "DagRunQueuedAtDeadline",
        &bases,
        namespace(py, "Use the time the DagRun was queued.")?,
    ))?;
    module.add("DagRunQueuedAtDeadline", &queued)?;

    // Keep dataclass fields and subclass behavior for Python callers and serializers.
    let fixed = namespace(py, "A reference to a fixed datetime.")?;
    fixed.set_item(
        "__annotations__",
        [("_datetime", "datetime")].into_py_dict(py)?,
    )?;
    fixed.set_item(
        "serialize_reference",
        partialmethod.call1((wrap_pyfunction!(serialize_fixed, module)?,))?,
    )?;
    fixed.set_item(
        "deserialize_reference",
        classmethod.call1((wrap_pyfunction!(deserialize_fixed, module)?,))?,
    )?;
    let fixed = dataclass.call1((class.call1(("FixedDatetimeDeadline", &bases, fixed))?,))?;
    module.add("FixedDatetimeDeadline", &fixed)?;

    let average = namespace(
        py,
        "A reference based on the average runtime of past DagRuns.",
    )?;
    average.set_item(
        "__annotations__",
        [("max_runs", "int"), ("min_runs", "int | None")].into_py_dict(py)?,
    )?;
    average.set_item("min_runs", py.None())?;
    average.set_item("DEFAULT_LIMIT", DEFAULT_LIMIT)?;
    average.set_item(
        "__post_init__",
        partialmethod.call1((wrap_pyfunction!(init_average, module)?,))?,
    )?;
    average.set_item(
        "serialize_reference",
        partialmethod.call1((wrap_pyfunction!(serialize_average, module)?,))?,
    )?;
    average.set_item(
        "deserialize_reference",
        classmethod.call1((wrap_pyfunction!(deserialize_average, module)?,))?,
    )?;
    let average = dataclass.call1((class.call1(("AverageRuntimeDeadline", &bases, average))?,))?;
    module.add("AverageRuntimeDeadline", &average)?;

    let reference = namespace(
        py,
        "Built-in deadline references and custom reference registration.",
    )?;
    let types = namespace(
        py,
        "Group references by the DagRun lifecycle event that evaluates them.",
    )?;
    types.set_item("__qualname__", "DeadlineReference.TYPES")?;
    let created = PyTuple::new(py, [&logical, &fixed, &average])?;
    let queued_types = PyTuple::new(py, [&queued])?;
    types.set_item("DAGRUN_CREATED", &created)?;
    types.set_item("DAGRUN_QUEUED", &queued_types)?;
    types.set_item("DAGRUN", created.as_any().add(&queued_types)?)?;
    reference.set_item("TYPES", class.call1(("TYPES", &no_bases, types))?)?;
    reference.set_item("DAGRUN_LOGICAL_DATE", logical.call0()?)?;
    reference.set_item("DAGRUN_QUEUED_AT", queued.call0()?)?;
    // Used by Airflow's DAG tests for a reference outside the DagRun categories.
    let temporary = class.call1((
        "TemporaryTestDeadlineForTypeChecking",
        &bases,
        namespace(py, "")?,
    ))?;
    reference.set_item("_TEMPORARY_TEST_REFERENCE", temporary.call0()?)?;
    for (name, function) in [
        (
            "AVERAGE_RUNTIME",
            wrap_pyfunction!(average_runtime, module)?,
        ),
        ("FIXED_DATETIME", wrap_pyfunction!(fixed_datetime, module)?),
        (
            "register_custom_reference",
            wrap_pyfunction!(register_custom_reference, module)?,
        ),
    ] {
        reference.set_item(name, classmethod.call1((function,))?)?;
    }
    module.add(
        "DeadlineReference",
        class.call1(("DeadlineReference", &no_bases, reference))?,
    )?;
    module.add_function(wrap_pyfunction!(deadline_reference, module)?)?;

    let interval = namespace(
        py,
        "A deadline interval configured in seconds through an Airflow Variable.",
    )?;
    interval.set_item("__annotations__", [("key", "str")].into_py_dict(py)?)?;
    interval.set_item(
        "resolve",
        partialmethod.call1((wrap_pyfunction!(resolve, module)?,))?,
    )?;
    interval.set_item("__slots__", ("key", "__weakref__"))?;
    interval.set_item(
        "__getstate__",
        partialmethod.call1((wrap_pyfunction!(interval_state, module)?,))?,
    )?;
    interval.set_item(
        "__setstate__",
        partialmethod.call1((wrap_pyfunction!(restore_interval, module)?,))?,
    )?;
    let interval = class.call1(("VariableInterval", &no_bases, interval))?;
    let options = [("frozen", true)].into_py_dict(py)?;
    module.add(
        "VariableInterval",
        dataclass.call((interval,), Some(&options))?,
    )?;

    let alert = namespace(
        py,
        "A deadline reference, interval, and callback to invoke when missed.",
    )?;
    for (name, function) in [
        ("__init__", wrap_pyfunction!(init_alert, module)?),
        ("__eq__", wrap_pyfunction!(alert_eq, module)?),
        ("__hash__", wrap_pyfunction!(alert_hash, module)?),
    ] {
        alert.set_item(name, partialmethod.call1((function,))?)?;
    }
    module.add(
        "DeadlineAlert",
        class.call1(("DeadlineAlert", &no_bases, alert))?,
    )
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || {
            let module = PyModule::new(py, MODULE_PATH)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            Ok::<_, PyErr>(module.unbind())
        })?
        .bind(py)
        .clone())
}
