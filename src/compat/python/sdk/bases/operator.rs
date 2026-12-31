use crate::compat::definition_context as scope;
use crate::compat::setup_teardown::SetupTeardownContext;
use crate::compat::timezone::{register_default, utc_date};
use pyo3::exceptions::{PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.bases.operator";
type Obj<'p> = Bound<'p, PyAny>;
type Dict<'p> = Bound<'p, PyDict>;

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
    Ok(m)
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(chain, m)?)?;
    m.add_function(wrap_pyfunction!(chain_linear, m)?)?;
    m.add_function(wrap_pyfunction!(cross_downstream, m)?)?;
    m.add_function(wrap_pyfunction!(get_merged_defaults, m)?)?;
    m.add_function(wrap_pyfunction!(parse_retries, m)?)?;
    m.add_function(wrap_pyfunction!(coerce_timedelta, m)?)?;
    m.add_class::<Resources>()?;
    m.add_function(wrap_pyfunction!(coerce_resources, m)?)?;
    let py = m.py();
    crate::compat::abstract_operator::install(m)?;
    register_default(m)?;
    let builtins = py.import("builtins")?;
    m.add(
        "__all__",
        vec![
            "BaseAsyncOperator",
            "BaseOperator",
            "chain",
            "chain_linear",
            "cross_downstream",
        ],
    )?;
    exports(m)?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item(
        "__new__",
        builtins.call_method1("staticmethod", (wrap_pyfunction!(new_operator, m)?,))?,
    )?;
    ns.set_item(
        "_apply_defaults",
        builtins.call_method1("staticmethod", (wrap_pyfunction!(apply_defaults, m)?,))?,
    )?;
    let meta = builtins.call_method1(
        "type",
        (
            "BaseOperatorMeta",
            (py.import("abc")?.getattr("ABCMeta")?,),
            ns,
        ),
    )?;
    m.add("BaseOperatorMeta", &meta)?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    declare(m, &ns)?;
    declare_methods(m, &ns)?;
    ns.set_item("partial", Py::new(py, Partial)?)?;
    let method = py.import("functools")?.getattr("partialmethod")?;
    ns.set_item(
        "_convert__dag",
        method.call1((wrap_pyfunction!(register, m)?,))?,
    )?;
    ns.set_item(
        "_set_xcomargs_dependencies",
        method.call1((wrap_pyfunction!(dependencies, m)?,))?,
    )?;
    ns.set_item(
        "_set_xcomargs_dependency",
        method.call1((wrap_pyfunction!(dependency, m)?,))?,
    )?;
    ns.set_item(
        "prepare_for_execution",
        method.call1((wrap_pyfunction!(prepare_for_execution, m)?,))?,
    )?;
    ns.set_item("defer", method.call1((wrap_pyfunction!(defer, m)?,))?)?;
    ns.set_item(
        "resume_execution",
        method.call1((wrap_pyfunction!(resume_execution, m)?,))?,
    )?;
    ns.set_item(
        "render_template_fields",
        method.call1((wrap_pyfunction!(render_template_fields, m)?,))?,
    )?;
    let operator = meta.call1(("BaseOperator", (m.getattr("AbstractOperator")?,), ns))?;
    m.add("BaseOperator", &operator)?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item("is_async", true)?;
    ns.set_item(
        "aexecute",
        method.call1((wrap_pyfunction!(unimplemented_execute, m)?,))?,
    )?;
    ns.set_item("execute", wrap_pyfunction!(execute, m)?)?;
    m.add(
        "BaseAsyncOperator",
        meta.call1(("BaseAsyncOperator", (operator,), ns))?,
    )?;
    Ok(())
}

#[pyfunction]
fn register<'p>(task: Obj<'p>, dag: Obj<'p>) -> PyResult<Obj<'p>> {
    if dag.is_none() {
        return Ok(dag);
    }
    if !dag.is_instance(
        &task
            .py()
            .import("airflow.sdk.definitions.dag")?
            .getattr("DAG")?,
    )? {
        return Err(PyTypeError::new_err(format!(
            "Expected dag; received {}",
            dag.get_type().name()?
        )));
    }
    let current = task.getattr("_dag")?;
    if !current.is_none() && !current.is(&dag) {
        return Err(PyValueError::new_err(format!(
            "The dag assigned to {task} can not be changed."
        )));
    }
    if !task.getattr("_BaseOperator__from_mapped")?.is_truthy()?
        && !dag
            .getattr("task_dict")?
            .call_method1("get", (task.getattr("task_id")?,))?
            .is(&task)
    {
        dag.call_method1("add_task", (&task,))?;
    }
    Ok(dag)
}

#[pyfunction]
fn dependencies(task: Obj<'_>) -> PyResult<()> {
    let unset = task
        .py()
        .import("airflow.sdk.definitions.param")?
        .getattr("NOTSET")?;
    for field in task.getattr("template_fields")?.try_iter()? {
        let field = field?;
        let value = task
            .py()
            .import("builtins")?
            .call_method1("getattr", (&task, &field, &unset))?;
        if !value.is(&unset) {
            dependency(task.clone(), field, value)?;
        }
    }
    Ok(())
}
#[pyfunction]
fn dependency(task: Obj<'_>, field: Obj<'_>, newvalue: Obj<'_>) -> PyResult<()> {
    if task.getattr("template_fields")?.contains(field)? {
        task.py()
            .import("airflow.sdk.definitions.xcom_arg")?
            .getattr("XComArg")?
            .call_method1("apply_upstream_relationship", (task, newvalue))?;
    }
    Ok(())
}
#[pyfunction]
fn parse_retries(retries: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = retries.py();
    if retries.is_none() {
        return py.import("builtins")?.getattr("int")?.call0();
    }
    py.import("builtins")?
        .getattr("int")?
        .call1((&retries,))
        .or_else(|e| {
            if e.is_instance_of::<PyTypeError>(py) || e.is_instance_of::<PyValueError>(py) {
                Err(PyRuntimeError::new_err(format!(
                    "'retries' type must be int, not {}",
                    retries.get_type().name()?
                )))
            } else {
                Err(e)
            }
        })
}
#[pyfunction(signature=(value,*,key=None))]
fn coerce_timedelta<'p>(value: Obj<'p>, key: Option<Obj<'p>>) -> PyResult<Obj<'p>> {
    let _ = key;
    let delta = value.py().import("datetime")?.getattr("timedelta")?;
    if value.is_instance(&delta)? {
        Ok(value)
    } else {
        delta.call1((0, value))
    }
}
#[pyclass(frozen, get_all, module = "airflow.sdk.bases.operator")]
struct Resource {
    name: &'static str,
    units_str: &'static str,
    qty: Py<PyAny>,
}

#[pymethods]
impl Resource {
    fn to_dict<'p>(&self, py: Python<'p>) -> PyResult<Dict<'p>> {
        let result = PyDict::new(py);
        result.set_item("name", self.name)?;
        result.set_item("units_str", self.units_str)?;
        result.set_item("qty", &self.qty)?;
        Ok(result)
    }

    fn __eq__(&self, py: Python<'_>, other: &Self) -> PyResult<bool> {
        self.to_dict(py)?.eq(other.to_dict(py)?)
    }
}

#[pyclass(frozen, get_all, module = "airflow.sdk.bases.operator")]
struct Resources {
    cpus: Py<Resource>,
    ram: Py<Resource>,
    disk: Py<Resource>,
    gpus: Py<Resource>,
}

#[pymethods]
impl Resources {
    #[new]
    #[pyo3(signature = (cpus=None, ram=None, disk=None, gpus=None))]
    fn new(
        py: Python<'_>,
        cpus: Option<Obj<'_>>,
        ram: Option<Obj<'_>>,
        disk: Option<Obj<'_>>,
        gpus: Option<Obj<'_>>,
    ) -> PyResult<Self> {
        let resource = |key: &str, name: &'static str, units_str, value: Option<Obj<'_>>| {
            let qty = match value {
                Some(qty) => qty,
                None => py
                    .import("airflow.sdk.configuration")?
                    .getattr("conf")?
                    .call_method1("getint", ("operators", format!("default_{key}")))?,
            };
            if qty.lt(0)? {
                return Err(PyValueError::new_err(format!(
                    "{name} quantity must be non-negative"
                )));
            }
            Py::new(
                py,
                Resource {
                    name,
                    units_str,
                    qty: qty.unbind(),
                },
            )
        };
        Ok(Self {
            cpus: resource("cpus", "CPU", "core(s)", cpus)?,
            ram: resource("ram", "RAM", "MB", ram)?,
            disk: resource("disk", "Disk", "MB", disk)?,
            gpus: resource("gpus", "GPU", "gpu(s)", gpus)?,
        })
    }

    fn to_dict<'p>(&self, py: Python<'p>) -> PyResult<Dict<'p>> {
        let result = PyDict::new(py);
        for (key, value) in [
            ("cpus", &self.cpus),
            ("ram", &self.ram),
            ("disk", &self.disk),
            ("gpus", &self.gpus),
        ] {
            result.set_item(key, value.get().to_dict(py)?)?;
        }
        Ok(result)
    }

    #[staticmethod]
    fn from_dict(resources_dict: Obj<'_>) -> PyResult<Self> {
        let qty = |key: &str| resources_dict.get_item(key)?.get_item("qty").map(Some);
        Self::new(
            resources_dict.py(),
            qty("cpus")?,
            qty("ram")?,
            qty("disk")?,
            qty("gpus")?,
        )
    }

    fn __eq__(&self, py: Python<'_>, other: &Self) -> PyResult<bool> {
        self.to_dict(py)?.eq(other.to_dict(py)?)
    }

    fn __reduce__<'p>(&self, py: Python<'p>) -> PyResult<(Obj<'p>, (Dict<'p>,))> {
        Ok((
            py.get_type::<Self>().getattr("from_dict")?,
            (self.to_dict(py)?,),
        ))
    }
}

#[pyfunction]
fn coerce_resources(resources: Obj<'_>) -> PyResult<Obj<'_>> {
    if resources.is_none() || resources.is_instance_of::<Resources>() {
        return Ok(resources);
    }
    resources
        .py()
        .get_type::<Resources>()
        .call((), Some(resources.cast()?))
}

fn mixin(py: Python<'_>) -> PyResult<Obj<'_>> {
    py.import("airflow.sdk.definitions.param")?
        .getattr("DependencyMixin")
}
#[pyfunction(signature=(*tasks))]
fn chain(tasks: &Bound<'_, PyTuple>) -> PyResult<()> {
    let dependency = mixin(tasks.py())?;
    let sequence = tasks.py().import("collections.abc")?.getattr("Sequence")?;
    for i in 1..tasks.len() {
        let a = tasks.get_item(i - 1)?;
        let b = tasks.get_item(i)?;
        if a.is_instance(&dependency)? {
            a.call_method1("set_downstream", (b,))?;
        } else if b.is_instance(&dependency)? {
            b.call_method1("set_upstream", (a,))?;
        } else if !a.is_instance(&sequence)? || !b.is_instance(&sequence)? {
            return Err(PyTypeError::new_err(format!(
                "Chain not supported between instances of {} and {}",
                a.get_type(),
                b.get_type()
            )));
        } else if a.len()? != b.len()? {
            return Err(PyValueError::new_err(format!(
                "Chain not supported for different length Iterable. Got {} and {}.",
                a.len()?,
                b.len()?
            )));
        } else {
            for (u, d) in a.try_iter()?.zip(b.try_iter()?) {
                u?.call_method1("set_downstream", (d?,))?;
            }
        }
    }
    Ok(())
}
#[pyfunction]
fn cross_downstream(from_tasks: Obj<'_>, to_tasks: Obj<'_>) -> PyResult<()> {
    for t in from_tasks.try_iter()? {
        t?.call_method1("set_downstream", (&to_tasks,))?;
    }
    Ok(())
}
#[pyfunction(signature=(*elements))]
fn chain_linear(elements: &Bound<'_, PyTuple>) -> PyResult<()> {
    if elements.is_empty() {
        return Err(PyValueError::new_err("No tasks provided; nothing to do."));
    }
    let py = elements.py();
    let edge = py
        .import("airflow.sdk.definitions.edges")?
        .getattr("EdgeModifier")?;
    let node = mixin(py)?;
    let mut prev = py.None().into_bound(py);
    let mut linked = false;
    for elem in elements.iter() {
        if elem.is_instance(&edge)? {
            return Err(PyValueError::new_err(
                "Labels are not supported by chain_linear",
            ));
        }
        if !prev.is_none() {
            for task in prev.try_iter()? {
                task?.rshift(&elem)?;
                linked = true;
            }
        }
        prev = if elem.is_instance(&node)? {
            PyTuple::new(py, [elem])?.into_any()
        } else {
            elem
        };
    }
    if !linked {
        return Err(PyValueError::new_err(
            "No dependencies were set. Did you forget to expand with `*`?",
        ));
    }
    Ok(())
}

// A provider may already have loaded the SDK metaclass, whose decorator
// requires Python function globals that native constructors do not have.
pub(crate) fn native_constructor(func: Obj<'_>) -> PyResult<Obj<'_>> {
    Ok(Bound::new(func.py(), apply_defaults(func)?)?.into_any())
}

#[pyfunction(signature=(cls,name,bases,namespace,/,**kwargs))]
fn new_operator<'p>(
    cls: Obj<'p>,
    name: Obj<'p>,
    bases: Obj<'p>,
    namespace: Dict<'p>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<Obj<'p>> {
    let py = cls.py();
    if let Some(func) = namespace.get_item("execute")?
        && func.is_callable()
        && !py
            .import("builtins")?
            .call_method1("getattr", (&func, "__isabstractmethod__", false))?
            .is_truthy()?
    {
        namespace.set_item(
            "execute",
            py.import(MODULE_PATH)?
                .getattr("ExecutorSafeguard")?
                .call_method1("decorator", (func,))?,
        )?;
    }
    let result = py.import("abc")?.getattr("ABCMeta")?.call_method(
        "__new__",
        (&cls, name, bases, &namespace),
        kwargs.as_ref(),
    )?;
    if namespace.contains("__init__")? {
        let init = result.getattr("__init__")?;
        if !init.hasattr("_BaseOperatorMeta__param_names")? {
            result.setattr("__init__", cls.call_method1("_apply_defaults", (init,))?)?;
        }
    }
    Ok(result)
}

fn declare_methods(m: &Bound<'_, PyModule>, ns: &Dict<'_>) -> PyResult<()> {
    let py = m.py();
    let b = py.import("builtins")?;
    let f = py.import("functools")?;
    let method = f.getattr("partialmethod")?;
    for key in [
        "_dag",
        "_logger_name",
        "_task_display_name",
        "start_trigger_args",
        "task_concurrency",
    ] {
        ns.set_item(key, py.None())?;
    }
    for key in [
        "_BaseOperator__instantiated",
        "_BaseOperator__from_mapped",
        "_lock_for_execution",
        "start_from_trigger",
        "overwrite_rtif_after_execution",
    ] {
        ns.set_item(key, false)?;
    }
    for key in [
        "template_fields",
        "template_ext",
        "deserialization_allowed_class_fields",
        "shallow_copy_attrs",
    ] {
        ns.set_item(key, PyTuple::empty(py))?;
    }
    ns.set_item(
        "_base_operator_shallow_copy_attrs",
        ("user_defined_macros", "user_defined_filters", "params"),
    )?;
    ns.set_item("template_fields_renderers", PyDict::new(py))?;
    ns.set_item("_log_config_logger_name", "airflow.task.operators")?;
    ns.set_item("ui_color", "#fff")?;
    ns.set_item("ui_fgcolor", "#000")?;
    ns.set_item(
        "dag",
        b.call_method1(
            "property",
            (wrap_pyfunction!(dag, m)?, wrap_pyfunction!(set_dag, m)?),
        )?,
    )?;
    for key in [
        "operator_class",
        "task_type",
        "task_display_name",
        "operator_name",
        "roots",
        "leaves",
        "output",
        "has_on_execute_callback",
        "has_on_failure_callback",
        "has_on_success_callback",
        "has_on_retry_callback",
        "has_on_skipped_callback",
        "has_retry_policy",
    ] {
        ns.set_item(
            key,
            b.call_method1(
                "property",
                (f.call_method1("partial", (wrap_pyfunction!(property, m)?, key))?,),
            )?,
        )?;
    }
    for (key, func) in [
        ("__setattr__", wrap_pyfunction!(assign, m)?),
        ("__repr__", wrap_pyfunction!(representation, m)?),
        ("__eq__", wrap_pyfunction!(equal, m)?),
        ("__hash__", wrap_pyfunction!(hash, m)?),
        ("__deepcopy__", wrap_pyfunction!(deepcopy, m)?),
        ("__getstate__", wrap_pyfunction!(state, m)?),
        ("add_inlets", wrap_pyfunction!(add_inlets, m)?),
        ("add_outlets", wrap_pyfunction!(add_outlets, m)?),
        ("__lt__", wrap_pyfunction!(inlet, m)?),
        ("__gt__", wrap_pyfunction!(outlet, m)?),
        ("get_dag", wrap_pyfunction!(get_dag, m)?),
        ("has_dag", wrap_pyfunction!(has_dag, m)?),
        ("unmap", wrap_pyfunction!(unmap, m)?),
        (
            "expand_start_trigger_args",
            wrap_pyfunction!(trigger_args, m)?,
        ),
        ("serialize_for_task_group", wrap_pyfunction!(serialize, m)?),
        ("on_kill", wrap_pyfunction!(noop, m)?),
        ("pre_execute", wrap_pyfunction!(noop, m)?),
        ("post_execute", wrap_pyfunction!(noop, m)?),
        (
            "_validate_start_from_trigger_kwargs",
            wrap_pyfunction!(validate_trigger, m)?,
        ),
    ] {
        ns.set_item(key, method.call1((func,))?)?;
    }
    ns.set_item("execute", wrap_pyfunction!(unimplemented_execute, m)?)?;
    ns.set_item(
        "get_serialized_fields",
        b.call_method1("classmethod", (wrap_pyfunction!(serialized, m)?,))?,
    )?;
    for (key, func) in [
        ("_convert_retry_delay", wrap_pyfunction!(delay, m)?),
        ("_convert_max_retry_delay", wrap_pyfunction!(delay, m)?),
        ("_convert_resources", wrap_pyfunction!(coerce_resources, m)?),
        ("_convert_retries", wrap_pyfunction!(parse_retries, m)?),
    ] {
        ns.set_item(key, b.call_method1("staticmethod", (func,))?)?;
    }
    Ok(())
}

#[pyfunction]
fn delay(value: Obj<'_>) -> PyResult<Obj<'_>> {
    if value.is_none() {
        Ok(value)
    } else {
        coerce_timedelta(value, None)
    }
}
#[pyfunction]
fn assign<'p>(task: Obj<'p>, key: &str, mut value: Obj<'p>) -> PyResult<()> {
    let py = task.py();
    let convert = format!("_convert_{key}");
    if task.hasattr(&convert)? {
        value = task.call_method1(convert, (&value,))?;
    }
    if matches!(key, "is_setup" | "is_teardown")
        && value.is_truthy()?
        && task
            .getattr(if key == "is_setup" {
                "is_teardown"
            } else {
                "is_setup"
            })?
            .is_truthy()?
    {
        return Err(PyValueError::new_err(
            "A task cannot be both setup and teardown",
        ));
    }
    py.import("builtins")?
        .getattr("object")?
        .call_method1("__setattr__", (&task, key, &value))?;
    if task.getattr("_BaseOperator__from_mapped")?.is_truthy()?
        || task.getattr("_lock_for_execution")?.is_truthy()?
    {
        return Ok(());
    }
    if let Ok(init) = task.getattr("_BaseOperator__init_kwargs")
        && init.contains(key)?
    {
        init.set_item(key, &value)?;
    }
    if task.getattr("_BaseOperator__instantiated")?.is_truthy()?
        && task.getattr("template_fields")?.contains(key)?
    {
        task.call_method1("_set_xcomargs_dependency", (key, value))?;
    }
    Ok(())
}

#[pyfunction]
fn property<'p>(name: &str, task: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = task.py();
    match name {
        "operator_class" => Ok(task.get_type().into_any()),
        "task_type" => task.get_type().getattr("__name__"),
        "operator_name" => py.import("builtins")?.call_method1(
            "getattr",
            (&task, "custom_operator_name", task.getattr("task_type")?),
        ),
        "task_display_name" => {
            let display = task.getattr("_task_display_name")?;
            if display.is_truthy()? {
                Ok(display)
            } else {
                task.getattr("task_id")
            }
        }
        "roots" | "leaves" => Ok(pyo3::types::PyList::new(py, [task])?.into_any()),
        "output" => py
            .import("airflow.sdk.definitions.xcom_arg")?
            .call_method1("XComArg", (task,)),
        _ => py
            .import("builtins")?
            .call_method1("bool", (task.getattr(&name[4..])?,)),
    }
}
#[pyfunction]
fn representation(task: Obj<'_>) -> PyResult<String> {
    Ok(format!(
        "<Task({}): {}>",
        task.getattr("task_type")?,
        task.getattr("task_id")?
    ))
}
#[pyfunction]
fn get_dag(task: Obj<'_>) -> PyResult<Obj<'_>> {
    task.getattr("_dag")
}
#[pyfunction]
fn has_dag(task: Obj<'_>) -> PyResult<bool> {
    Ok(!get_dag(task)?.is_none())
}
#[pyfunction]
fn dag(task: Obj<'_>) -> PyResult<Obj<'_>> {
    let dag = get_dag(task.clone())?;
    if dag.is_none() {
        Err(PyRuntimeError::new_err(format!(
            "Operator {task} has not been assigned to a Dag yet"
        )))
    } else {
        Ok(dag)
    }
}
#[pyfunction]
fn set_dag(task: Obj<'_>, value: Obj<'_>) -> PyResult<()> {
    task.setattr("_dag", value)
}
#[pyfunction]
fn unmap<'p>(task: Obj<'p>, resolve: Obj<'p>) -> Obj<'p> {
    let _ = resolve;
    task
}
#[pyfunction]
fn trigger_args<'p>(task: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    let _ = context;
    task.getattr("start_trigger_args")
}
#[pyfunction]
fn serialize(task: Obj<'_>) -> PyResult<(Obj<'_>, Obj<'_>)> {
    Ok((
        task.py()
            .import("airflow.sdk.api.datamodels._generated")?
            .getattr("DagAttributeTypes")?
            .getattr("OP")?,
        task.getattr("task_id")?,
    ))
}
#[pyfunction(signature=(_task,context=None,result=None))]
fn noop(_task: Obj<'_>, context: Option<Obj<'_>>, result: Option<Obj<'_>>) {
    let _ = (context, result);
}
#[pyfunction]
fn unimplemented_execute(_task: Obj<'_>, context: Obj<'_>) -> PyResult<()> {
    let _ = context;
    Err(pyo3::exceptions::PyNotImplementedError::new_err(()))
}
#[pyfunction]
fn validate_trigger(task: Obj<'_>) -> PyResult<()> {
    let args = task.getattr("start_trigger_args")?;
    if task.getattr("start_from_trigger")?.is_truthy()? && args.is_truthy()? {
        let kw = args.getattr("trigger_kwargs")?;
        if kw.is_truthy()? {
            for (key, val) in kw.cast::<PyDict>()?.iter() {
                if val.is_callable() {
                    return Err(PyValueError::new_err(format!(
                        "{} with task_id '{}' has a callable in trigger kwargs named '{key}', which is not allowed when start_from_trigger is enabled.",
                        task.get_type().name()?,
                        task.getattr("task_id")?
                    )));
                }
            }
        }
    }
    Ok(())
}
#[pyfunction]
fn serialized(cls: Obj<'_>) -> PyResult<Obj<'_>> {
    cls.getattr("_BaseOperator__serialized_fields")
}

const COMPARISON_FIELDS: &[&str] = &[
    "task_id",
    "dag_id",
    "owner",
    "email",
    "email_on_retry",
    "email_on_failure",
    "retries",
    "retry_delay",
    "retry_exponential_backoff",
    "max_retry_delay",
    "start_date",
    "end_date",
    "depends_on_past",
    "wait_for_downstream",
    "priority_weight",
    "execution_timeout",
    "has_on_execute_callback",
    "has_on_failure_callback",
    "has_on_success_callback",
    "has_on_retry_callback",
    "has_on_skipped_callback",
    "has_retry_policy",
    "do_xcom_push",
    "multiple_outputs",
    "allow_nested_operators",
    "executor",
];

#[pyfunction]
fn equal(task: Obj<'_>, other: Obj<'_>) -> PyResult<bool> {
    if !task.get_type().is(&other.get_type()) {
        return Ok(false);
    }
    for &name in COMPARISON_FIELDS {
        if !task.getattr(name)?.eq(other.getattr(name)?)? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[pyfunction]
fn hash(task: Obj<'_>) -> PyResult<isize> {
    let mut components = vec![task.get_type().into_any()];
    for &name in COMPARISON_FIELDS {
        let value = task.getattr(name)?;
        components.push(match value.hash() {
            Ok(_) => value,
            Err(e) if e.is_instance_of::<PyTypeError>(task.py()) => value.repr()?.into_any(),
            Err(e) => return Err(e),
        });
    }
    PyTuple::new(task.py(), components)?.hash()
}

#[pyfunction]
fn state(task: Obj<'_>) -> PyResult<Dict<'_>> {
    let state = task.getattr("__dict__")?.cast_into::<PyDict>()?.copy()?;
    state.call_method1("pop", ("_log", task.py().None()))?;
    Ok(state)
}

#[pyfunction]
fn deepcopy<'p>(task: Obj<'p>, memo: Dict<'p>) -> PyResult<Obj<'p>> {
    let py = task.py();
    let cls = task.get_type();
    let result = cls.call_method1("__new__", (&cls,))?;
    memo.set_item(
        py.import("builtins")?.call_method1("id", (&task,))?,
        &result,
    )?;
    let shallow = cls.getattr("shallow_copy_attrs")?;
    let base = cls.getattr("_base_operator_shallow_copy_attrs")?;
    let copy = py.import("copy")?;
    let dict = result.getattr("__dict__")?;
    for (key, value) in task.getattr("__dict__")?.cast::<PyDict>()?.iter() {
        let cloned = if shallow.contains(&key)? || base.contains(&key)? {
            copy.call_method1("copy", (value,))?
        } else {
            copy.call_method1("deepcopy", (value, &memo))?
        };
        dict.set_item(key, cloned)?;
    }
    Ok(result)
}

#[pyfunction]
fn add_inlets(task: Obj<'_>, inlets: Obj<'_>) -> PyResult<()> {
    task.getattr("inlets")?.call_method1("extend", (inlets,))?;
    Ok(())
}
#[pyfunction]
fn add_outlets(task: Obj<'_>, outlets: Obj<'_>) -> PyResult<()> {
    task.getattr("outlets")?
        .call_method1("extend", (outlets,))?;
    Ok(())
}

fn lineage<'p>(task: Obj<'p>, other: Obj<'p>, method: &str) -> PyResult<Obj<'p>> {
    let py = task.py();
    let values = if other.is_instance(&py.import("collections.abc")?.getattr("Iterable")?)? {
        py.import("builtins")?.call_method1("list", (other,))?
    } else {
        pyo3::types::PyList::new(py, [other])?.into_any()
    };
    let attrs = py.import("attrs")?;
    for value in values.try_iter()? {
        let value = value?;
        if !attrs.call_method1("has", (&value,))?.is_truthy()? {
            return Err(PyTypeError::new_err(format!(
                "{value} is not a valid lineage item"
            )));
        }
    }
    task.call_method1(method, (values,))?;
    Ok(task)
}
#[pyfunction]
fn inlet<'p>(task: Obj<'p>, other: Obj<'p>) -> PyResult<Obj<'p>> {
    lineage(task, other, "add_inlets")
}
#[pyfunction]
fn outlet<'p>(task: Obj<'p>, other: Obj<'p>) -> PyResult<Obj<'p>> {
    lineage(task, other, "add_outlets")
}

#[pyfunction]
fn get_merged_defaults<'p>(
    dag: Obj<'p>,
    task_group: Obj<'p>,
    task_params: Obj<'p>,
    task_default_args: Obj<'p>,
) -> PyResult<(Obj<'p>, Obj<'p>)> {
    let py = dag.py();
    let mapping = py.import("collections.abc")?.getattr("Mapping")?;
    let params_type = py
        .import("airflow.sdk.definitions.param")?
        .getattr("ParamsDict")?;
    let (args, params) = if dag.is_truthy()? {
        let copy = py.import("copy")?;
        let args = copy.call_method1("copy", (dag.getattr("default_args")?,))?;
        let params = copy.call_method1("deepcopy", (dag.getattr("params")?,))?;
        params.call_method1("_fill_missing_param_source", ("dag",))?;
        if task_group.is_truthy()? {
            let group = task_group.getattr("default_args")?;
            if group.is_truthy()? && !group.is_instance(&mapping)? {
                return Err(PyTypeError::new_err("default_args must be a mapping"));
            }
            args.call_method1("update", (group,))?;
        }
        (args, params)
    } else {
        (PyDict::new(py).into_any(), params_type.call0()?)
    };
    let merge = |values: &Obj<'p>| -> PyResult<()> {
        let task = params_type.call1((values,))?;
        task.call_method1("_fill_missing_param_source", ("task",))?;
        params.call_method1("update", (task,))?;
        Ok(())
    };
    if task_params.is_truthy()? {
        if !task_params.is_instance(&mapping)? {
            return Err(PyTypeError::new_err(format!(
                "params must be a mapping, got {}",
                task_params.get_type()
            )));
        }
        merge(&task_params)?;
    }
    if task_default_args.is_truthy()? {
        if !task_default_args.is_instance(&mapping)? {
            return Err(PyTypeError::new_err(format!(
                "default_args must be a mapping, got {}",
                task_params.get_type()
            )));
        }
        args.call_method1("update", (&task_default_args,))?;
        let nested = task_default_args.call_method1("get", ("params",))?;
        if nested.is_truthy()? {
            merge(&nested)?;
        }
    }
    Ok((args, params))
}

// Keep the signature and mapping metadata on one callable shared by class and instance access.
#[pyclass]
struct Constructor(Py<PyAny>);
#[pymethods]
impl Constructor {
    fn __get__<'p>(
        &self,
        py: Python<'p>,
        instance: Option<Obj<'p>>,
        _owner: Option<Obj<'p>>,
    ) -> PyResult<Obj<'p>> {
        match instance {
            Some(obj) => py
                .import("types")?
                .getattr("MethodType")?
                .call1((&self.0, obj)),
            None => Ok(self.0.bind(py).clone()),
        }
    }
}

#[pyfunction]
fn apply_defaults(func: Obj<'_>) -> PyResult<Constructor> {
    let py = func.py();
    let params = py
        .import("inspect")?
        .call_method1("signature", (&func,))?
        .getattr("parameters")?;
    let mut names = vec![];
    let mut required = vec![];
    for item in params.call_method0("values")?.try_iter()? {
        let p = item?;
        let name = p.getattr("name")?.extract::<String>()?;
        let kind = p.getattr("kind")?;
        if name == "self"
            || kind.eq(p.getattr("VAR_POSITIONAL")?)?
            || kind.eq(p.getattr("VAR_KEYWORD")?)?
        {
            continue;
        }
        if name != "task_id" && p.getattr("default")?.is(&p.getattr("empty")?) {
            required.push(name.clone());
        }
        names.push(name);
    }
    required.sort();
    let functools = py.import("functools")?;
    let wrapper = functools.call_method1(
        "partial",
        (wrap_pyfunction!(construct, py)?, &func, &names, &required),
    )?;
    functools.call_method1("update_wrapper", (&wrapper, func))?;
    let set = py.import("builtins")?.getattr("set")?;
    wrapper.setattr("_BaseOperatorMeta__param_names", set.call1((names,))?)?;
    wrapper.setattr(
        "_BaseOperatorMeta__non_optional_args",
        set.call1((required,))?,
    )?;
    Ok(Constructor(wrapper.unbind()))
}

#[pyfunction(signature=(func,names,required,instance,/,*args,**kwargs))]
fn construct<'p>(
    func: Obj<'p>,
    names: Vec<String>,
    required: Vec<String>,
    instance: Obj<'p>,
    args: &Bound<'p, PyTuple>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<Obj<'p>> {
    let py = func.py();
    if !args.is_empty() {
        return Err(PyTypeError::new_err(
            "Use keyword arguments when initializing operators",
        ));
    }
    let mut kw = kwargs.unwrap_or_else(|| PyDict::new(py));

    let mapped = kw.call_method1(
        "pop",
        (
            "_airflow_from_mapped",
            py.import("builtins")?
                .call_method1("getattr", (&instance, "_BaseOperator__from_mapped", false))?,
        ),
    )?;
    let (dag, group) = context(
        py,
        kw.call_method1("get", ("dag",))?,
        kw.call_method1("get", ("task_group",))?,
    )?;
    if !dag.is_none() {
        kw.set_item("dag", &dag)?;
    }
    if !group.is_none() {
        kw.set_item("task_group", &group)?;
    }
    let (mut defaults, params) = get_merged_defaults(
        dag,
        group,
        kw.call_method1("pop", ("params", py.None()))?,
        kw.call_method1("pop", ("default_args", py.None()))?,
    )?;
    for name in names {
        if !kw.contains(&name)? && defaults.contains(&name)? {
            kw.set_item(&name, defaults.get_item(&name)?)?;
        }
    }
    let mut missing = vec![];
    for name in required {
        if !kw.contains(&name)? {
            missing.push(format!("'{name}'"));
        }
    }
    if !missing.is_empty() {
        return Err(PyTypeError::new_err(format!(
            "missing keyword argument{} {}",
            if missing.len() > 1 { "s" } else { "" },
            missing.join(", ")
        )));
    }
    if params.is_truthy()? {
        kw.set_item("params", params)?;
    }
    if instance.hasattr("_hook_apply_defaults")? {
        kw.set_item("default_args", &defaults)?;
        kw = instance
            .call_method("_hook_apply_defaults", (), Some(&kw))?
            .get_item(1)?
            .cast_into()?;
        defaults = kw.call_method1("pop", ("default_args", PyDict::new(py)))?;
    }
    let set = py
        .import("builtins")?
        .getattr("object")?
        .getattr("__setattr__")?;
    let init = "_BaseOperator__init_kwargs";
    if !instance.hasattr(init)? {
        set.call1((&instance, init, PyDict::new(py)))?;
    }
    set.call1((&instance, "_BaseOperator__from_mapped", &mapped))?;
    kw.set_item("default_args", defaults)?;
    let result = func.call((&instance,), Some(&kw))?;
    kw.del_item("default_args")?;
    instance.getattr(init)?.call_method1("update", (kw,))?;
    if instance.hasattr("_validate_start_from_trigger_kwargs")? {
        instance.call_method0("_validate_start_from_trigger_kwargs")?;
    }
    if !mapped.is_truthy()? && func.is(&instance.getattr("__init__")?.getattr("__wrapped__")?) {
        instance.call_method0("_set_xcomargs_dependencies")?;
        set.call1((&instance, "_BaseOperator__instantiated", true))?;
    }
    Ok(result)
}

fn context<'p>(
    py: Python<'p>,
    mut dag: Obj<'p>,
    mut group: Obj<'p>,
) -> PyResult<(Obj<'p>, Obj<'p>)> {
    if dag.is_none() {
        dag = scope::current_dag(py);
    }
    if dag.is_truthy()? && !group.is_truthy()? {
        group = scope::current_group(py, Some(&dag))?;
    }
    Ok((dag, group))
}

const CALLBACKS: [&str; 5] = [
    "on_execute_callback",
    "on_failure_callback",
    "on_retry_callback",
    "on_success_callback",
    "on_skipped_callback",
];

fn declare(m: &Bound<'_, PyModule>, ns: &Dict<'_>) -> PyResult<()> {
    let py = m.py();
    let b = py.import("builtins")?;
    let mapping = PyDict::new(py);
    for key in [
        "owner",
        "email_on_failure",
        "email_on_retry",
        "ignore_first_depends_on_past",
        "pool_slots",
        "priority_weight",
        "queue",
        "retries",
        "retry_delay",
        "trigger_rule",
        "wait_for_past_depends_before_skipping",
        "weight_rule",
    ] {
        mapping.set_item(key, m.getattr(format!("DEFAULT_{}", key.to_uppercase()))?)?;
    }
    mapping.set_item(
        "execution_timeout",
        m.getattr("DEFAULT_TASK_EXECUTION_TIMEOUT")?,
    )?;
    mapping.set_item("allow_nested_operators", true)?;
    mapping.set_item("retry_exponential_backoff", 0)?;
    mapping.set_item("executor_config", PyDict::new(py))?;
    for key in ["depends_on_past", "wait_for_downstream"] {
        mapping.set_item(key, false)?;
    }
    for key in ["map_index_template", "retry_policy"] {
        mapping.set_item(key, py.None())?;
    }
    for key in CALLBACKS.into_iter().chain(["inlets", "outlets"]) {
        mapping.set_item(key, pyo3::types::PyList::empty(py))?;
    }
    m.add("OPERATOR_DEFAULTS", &mapping)?;
    let fields = mapping.copy()?;
    for key in CALLBACKS.into_iter().chain([
        "inlets",
        "outlets",
        "executor_config",
        "email",
        "max_retry_delay",
        "start_date",
        "end_date",
        "dag",
        "params",
        "default_args",
        "pool",
        "sla",
        "pre_execute",
        "post_execute",
        "resources",
        "run_as_user",
        "max_active_tis_per_dag",
        "max_active_tis_per_dagrun",
        "executor",
        "task_group",
        "doc",
        "doc_md",
        "doc_json",
        "doc_yaml",
        "doc_rst",
        "task_display_name",
        "logger_name",
        "render_template_as_native_obj",
    ]) {
        fields.set_item(key, py.None())?;
    }
    fields.set_item("do_xcom_push", true)?;
    fields.set_item("multiple_outputs", false)?;
    let types = PyDict::new(py);
    for (ty, names) in [
        (
            "str",
            "task_id queue pool trigger_rule run_as_user map_index_template executor doc doc_md doc_json doc_yaml doc_rst task_display_name logger_name",
        ),
        (
            "bool",
            "email_on_retry email_on_failure depends_on_past ignore_first_depends_on_past wait_for_past_depends_before_skipping wait_for_downstream do_xcom_push multiple_outputs allow_nested_operators",
        ),
        (
            "int",
            "retries priority_weight pool_slots task_concurrency max_active_tis_per_dag max_active_tis_per_dagrun",
        ),
    ] {
        for name in names.split_whitespace() {
            types.set_item(name, b.getattr(ty)?)?;
        }
    }
    types.set_item(
        "email",
        (
            b.getattr("str")?,
            py.import("collections.abc")?.getattr("Sequence")?,
        ),
    )?;
    types.set_item(
        "retry_exponential_backoff",
        (b.getattr("int")?, b.getattr("float")?),
    )?;
    for key in ["start_date", "end_date"] {
        types.set_item(key, py.import("datetime")?.getattr("datetime")?)?;
    }
    m.add("BASEOPERATOR_ARGS_EXPECTED_TYPES", types)?;
    // Drive introspection, default merging and argument validation from the same field set.
    let inspect = py.import("inspect")?;
    let param = inspect.getattr("Parameter")?;
    let keyword = param.getattr("KEYWORD_ONLY")?;
    let mut params = vec![
        param.call1(("self", param.getattr("POSITIONAL_OR_KEYWORD")?))?,
        param.call1(("task_id", &keyword))?,
    ];
    // Only persist execution settings and graph metadata. Hooks and callbacks
    // are represented by their presence flags in serialized DAGs.
    let mut serialized = vec![
        "task_id",
        "task_type",
        "downstream_task_ids",
        "returns_dag_result",
        "template_fields",
        "template_ext",
        "template_fields_renderers",
        "ui_color",
        "ui_fgcolor",
        "is_setup",
        "is_teardown",
        "on_failure_fail_dagrun",
        "start_trigger_args",
        "start_from_trigger",
        "_needs_expansion",
        "has_retry_policy",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();
    for (key, value) in fields.iter() {
        let name = key.extract::<String>()?;
        if CALLBACKS.contains(&name.as_str()) {
            serialized.push(format!("has_{name}"));
        } else if !matches!(
            name.as_str(),
            "default_args" | "sla" | "dag" | "task_group" | "retry_policy"
        ) {
            serialized.push(attribute(&name).to_owned());
        }

        let opts = PyDict::new(py);
        opts.set_item("default", &value)?;
        params.push(param.call((key.clone(), &keyword), Some(&opts))?);
        if !matches!(
            key.extract::<String>()?.as_str(),
            "dag" | "task_display_name" | "pre_execute" | "post_execute"
        ) {
            ns.set_item(key, value)?;
        }
    }
    ns.set_item(
        "_BaseOperator__serialized_fields",
        b.call_method1("frozenset", (serialized,))?,
    )?;
    params.push(param.call1(("kwargs", param.getattr("VAR_KEYWORD")?))?);
    let init = py
        .import("functools")?
        .call_method1("partial", (wrap_pyfunction!(initialize, m)?, fields))?;
    init.setattr(
        "__signature__",
        inspect.call_method1("Signature", (params,))?,
    )?;
    init.setattr("__name__", "__init__")?;
    ns.set_item("__init__", init)?;
    ns.set_item("pool", m.getattr("DEFAULT_POOL_NAME")?)?;
    Ok(())
}

#[pyfunction(signature=(fields,task,/,*,task_id,**kwargs))]
fn initialize<'p>(
    fields: Dict<'p>,
    task: Obj<'p>,
    mut task_id: Obj<'p>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<()> {
    let py = task.py();
    let kw = kwargs.unwrap_or_else(|| PyDict::new(py));
    kw.call_method1("pop", ("_airflow_mapped_validation_only", py.None()))?;
    for key in kw.keys().iter() {
        if !fields.contains(&key)? {
            return Err(PyTypeError::new_err(format!(
                "Invalid arguments were passed to {} (task_id: {task_id}). Invalid argument: {key}",
                task.get_type().name()?
            )));
        }
    }
    let values = fields.copy()?;
    values.call_method1("update", (kw,))?;
    let group = values.as_any().get_item("task_group")?;
    let mapped = task.getattr("_BaseOperator__from_mapped")?.is_truthy()?;
    if group.is_truthy()? && !mapped {
        task_id = group.call_method1("child_id", (task_id,))?;
    }
    task.setattr("task_id", &task_id)?;
    if group.is_truthy()? && !mapped {
        group.call_method1("add", (&task,))?;
    }
    let m = py.import(MODULE_PATH)?;
    m.getattr("AbstractOperator")?
        .call_method1("__init__", (&task,))?;
    crate::compat::dag_node::validate_key(&task_id, crate::dag_graph::KeyKind::TaskOrDag)?;
    let sdk = py.import("airflow.sdk")?;
    let dag = values.call_method1("pop", ("dag",))?;
    let default_zone = py.import(MODULE_PATH)?.getattr("_default_timezone")?;
    for (key, mut value) in values.iter() {
        let name = key.extract::<String>()?;
        if matches!(name.as_str(), "default_args" | "sla") {
            continue;
        }
        let attr = attribute(&name);
        match attr {
            "params" => {
                value = py
                    .import("airflow.sdk.definitions.param")?
                    .call_method1("ParamsDict", (value,))?
            }
            "pool" if value.is_none() => value = m.getattr("DEFAULT_POOL_NAME")?,
            "pool_slots" if value.lt(1)? => {
                return Err(PyValueError::new_err(format!(
                    "pool slots for {task_id} cannot be less than 1"
                )));
            }
            "executor_config" if !value.is_truthy()? => value = PyDict::new(py).into_any(),
            "execution_timeout"
                if !value.is_none()
                    && !value.is_instance(&py.import("datetime")?.getattr("timedelta")?)? =>
            {
                return Err(PyTypeError::new_err("execution_timeout must be timedelta"));
            }
            "start_date" | "end_date" => {
                value = utc_date(value, &default_zone)?;
            }
            "trigger_rule" => value = sdk.call_method1("TriggerRule", (value,))?,
            "inlets" | "outlets" => value = collect(value)?,
            _ if CALLBACKS.contains(&attr) => value = collect(value)?,
            _ => {}
        }
        task.setattr(attr, value)?;
    }
    if task.getattr("wait_for_downstream")?.is_truthy()? {
        task.setattr("depends_on_past", true)?;
    }
    let templates = task.getattr("template_fields")?;
    if templates.is_instance_of::<pyo3::types::PyString>() {
        task.setattr("template_fields", vec![templates])?;
    }
    task.setattr("is_setup", false)?;
    task.setattr("is_teardown", false)?;
    SetupTeardownContext::update_context_map(task.clone())?;
    if !dag.is_none() {
        task.setattr("dag", dag)?;
    }
    let expected = py
        .import(MODULE_PATH)?
        .getattr("BASEOPERATOR_ARGS_EXPECTED_TYPES")?;
    let getattr = py.import("builtins")?.getattr("getattr")?;
    for (key, types) in expected.cast::<PyDict>()?.iter() {
        let value = getattr.call1((&task, &key, py.None()))?;
        if !value.is_none() && !value.is_instance(&types)? {
            return Err(PyTypeError::new_err(format!(
                "Task {} argument {key} expects {types}, got {}",
                task.getattr("task_id")?,
                value.get_type()
            )));
        }
    }
    let weight = task.getattr("priority_weight")?;
    if weight.gt(i32::MAX)? {
        task.setattr("priority_weight", i32::MAX)?;
    } else if weight.lt(i32::MIN)? {
        task.setattr("priority_weight", i32::MIN)?;
    }
    Ok(())
}

fn collect(value: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = value.py();
    if !value.is_truthy()? {
        return Ok(pyo3::types::PyList::empty(py).into_any());
    }
    if value.is_instance(&py.import("collections.abc")?.getattr("Collection")?)? {
        py.import("builtins")?.call_method1("list", (value,))
    } else {
        Ok(pyo3::types::PyList::new(py, [value])?.into_any())
    }
}

fn attribute(name: &str) -> &str {
    match name {
        "task_display_name" => "_task_display_name",
        "logger_name" => "_logger_name",
        "pre_execute" => "_pre_execute_hook",
        "post_execute" => "_post_execute_hook",
        other => other,
    }
}

#[pyfunction(signature=(task,context,jinja_env=None))]
fn render_template_fields<'p>(
    task: Obj<'p>,
    context: Obj<'p>,
    jinja_env: Option<Obj<'p>>,
) -> PyResult<()> {
    let env = match jinja_env {
        Some(env) if env.is_truthy()? => env,
        _ => task.call_method0("get_template_env")?,
    };
    let seen = task.py().import("builtins")?.getattr("set")?.call0()?;
    task.call_method1(
        "_do_render_template_fields",
        (&task, task.getattr("template_fields")?, context, env, seen),
    )?;
    Ok(())
}

#[pyfunction(signature=(task,*,trigger,method_name,kwargs=None,timeout=None))]
fn defer(
    task: Obj<'_>,
    trigger: Obj<'_>,
    method_name: Obj<'_>,
    kwargs: Option<Obj<'_>>,
    timeout: Option<Obj<'_>>,
) -> PyResult<()> {
    let py = task.py();
    let args = PyDict::new(py);
    args.set_item("trigger", trigger)?;
    args.set_item("method_name", method_name)?;
    args.set_item("kwargs", kwargs)?;
    args.set_item("timeout", timeout)?;
    Err(PyErr::from_value(
        py.import("airflow.sdk.exceptions")?
            .getattr("TaskDeferred")?
            .call((), Some(&args))?,
    ))
}

#[pyfunction(signature=(task,next_method,next_kwargs,context))]
fn resume_execution<'p>(
    task: Obj<'p>,
    next_method: &str,
    next_kwargs: Option<Dict<'p>>,
    context: Obj<'p>,
) -> PyResult<Obj<'p>> {
    let py = task.py();
    let kw = next_kwargs.unwrap_or_else(|| PyDict::new(py));
    let module = py.import(MODULE_PATH)?;
    if !module.getattr("TRIGGER_FAIL_REPR")?.eq(next_method)? {
        return task.call_method(next_method, (context,), Some(&kw));
    }
    if let Some(trace) = kw.get_item("traceback")?
        && !trace.is_none()
    {
        let lines = pyo3::types::PyString::new(py, "\n").call_method1("join", (trace,))?;
        task.getattr("log")?
            .call_method1("error", ("Trigger failed:\n%s", lines))?;
    }
    let reason = kw.call_method1("get", ("error", "Unknown"))?;
    let kind = if reason.eq(module
        .getattr("TriggerFailureReason")?
        .getattr("TRIGGER_TIMEOUT")?)?
    {
        "TaskDeferralTimeout"
    } else {
        "TaskDeferralError"
    };
    Err(PyErr::from_value(
        py.import("airflow.sdk.exceptions")?
            .getattr(kind)?
            .call1((reason,))?,
    ))
}
#[pyfunction]
fn execute<'p>(task: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    let asyncio = task.py().import("asyncio")?;
    if asyncio.call_method0("get_running_loop").is_ok() {
        return Err(PyRuntimeError::new_err(
            "event_loop() cannot be used from a running event loop",
        ));
    }
    let mut future = task.call_method1("aexecute", (context,))?;
    let timeout = task.getattr("execution_timeout")?;
    if timeout.is_truthy()? {
        future =
            asyncio.call_method1("wait_for", (future, timeout.call_method0("total_seconds")?))?;
    }
    asyncio.call_method1("run", (future,))
}

#[pyfunction]
fn prepare_for_execution(task: Obj<'_>) -> PyResult<Obj<'_>> {
    let copy = task.py().import("copy")?.call_method1("copy", (task,))?;
    copy.setattr("_lock_for_execution", true)?;
    Ok(copy)
}

fn exports(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add("TRIGGER_FAIL_REPR", "__fail__")?;
    let options = PyDict::new(py);
    options.set_item("module", MODULE_PATH)?;
    options.set_item("type", py.import("builtins")?.getattr("str")?)?;
    m.add(
        "TriggerFailureReason",
        py.import("enum")?.getattr("Enum")?.call(
            (
                "TriggerFailureReason",
                vec![
                    ("TRIGGER_TIMEOUT", "Trigger timeout"),
                    ("TRIGGER_FAILURE", "Trigger failure"),
                ],
            ),
            Some(&options),
        )?,
    )?;
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    ns.set_item(
        "tracker",
        py.import("contextvars")?
            .call_method1("ContextVar", ("ExecutorSafeguard_sentinel",))?,
    )?;
    ns.set_item(
        "test_mode",
        py.import("sys")?
            .getattr("modules")?
            .contains("airflow.configuration")?
            && py
                .import("airflow.sdk.configuration")?
                .getattr("conf")?
                .call_method1("getboolean", ("core", "unit_test_mode"))?
                .is_truthy()?,
    )?;
    let b = py.import("builtins")?;
    ns.set_item("sentinel_value", b.call_method0("object")?)?;
    ns.set_item(
        "decorator",
        b.call_method1("classmethod", (wrap_pyfunction!(decorate, m)?,))?,
    )?;
    m.add(
        "ExecutorSafeguard",
        b.call_method1("type", ("ExecutorSafeguard", PyTuple::empty(py), ns))?,
    )?;
    m.add_function(wrap_pyfunction!(event_loop, m)?)?;
    Ok(())
}

#[pyfunction]
fn event_loop(py: Python<'_>) -> PyResult<Loop> {
    let asyncio = py.import("asyncio")?;
    if asyncio.call_method0("get_running_loop").is_ok() {
        return Err(PyRuntimeError::new_err(
            "event_loop() cannot be used from a running event loop",
        ));
    }
    Ok(Loop(asyncio.call_method0("Runner")?.unbind()))
}
#[pyclass]
struct Loop(Py<PyAny>);
#[pymethods]
impl Loop {
    fn __enter__<'p>(&self, py: Python<'p>) -> PyResult<Obj<'p>> {
        self.0.bind(py).call_method0("get_loop")
    }
    fn __exit__(
        &self,
        py: Python<'_>,
        _kind: Obj<'_>,
        _value: Obj<'_>,
        _trace: Obj<'_>,
    ) -> PyResult<()> {
        self.0.bind(py).call_method0("close")?;
        Ok(())
    }
}

#[pyfunction]
fn decorate(cls: Obj<'_>, func: Obj<'_>) -> PyResult<Constructor> {
    let py = cls.py();
    let f = py.import("functools")?;
    let wrapper = f.call_method1("partial", (wrap_pyfunction!(guarded, py)?, cls, &func))?;
    f.call_method1("update_wrapper", (&wrapper, func))?;
    Ok(Constructor(wrapper.unbind()))
}
#[pyfunction(signature=(cls,func,task,/,*args,**kwargs))]
fn guarded(
    cls: Obj<'_>,
    func: Obj<'_>,
    task: Obj<'_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<Dict<'_>>,
) -> PyResult<Py<PyAny>> {
    let py = task.py();
    let kw = kwargs.unwrap_or_else(|| PyDict::new(py));
    let name = task.get_type().name()?;
    let sentinel = kw.call_method1("pop", (format!("{name}__sentinel"), py.None()))?;
    let tracker = cls.getattr("tracker")?;
    let authorized = sentinel.is(&cls.getattr("sentinel_value")?);
    let outside = !cls.getattr("test_mode")?.is_truthy()?
        && !tracker.call_method1("get", (py.None(),))?.is(&task);
    if !authorized && outside {
        let msg = format!("{name}.execute cannot be called outside of the Task Runner!");
        if !task.getattr("allow_nested_operators")?.is_truthy()? {
            return Err(PyRuntimeError::new_err(msg));
        }
        task.getattr("log")?.call_method1("warning", (msg,))?;
    }
    let token = if authorized || outside {
        Some(tracker.call_method1("set", (&task,))?)
    } else {
        None
    };
    let result = func.call(
        PyTuple::new(
            py,
            std::iter::once(task).chain(args.iter()).collect::<Vec<_>>(),
        )?,
        Some(&kw),
    );
    if let Some(t) = token {
        tracker.call_method1("reset", (t,))?;
    }
    result.map(Bound::unbind)
}

#[pyclass]
struct Partial;

#[pymethods]
impl Partial {
    fn __get__<'p>(
        &self,
        py: Python<'p>,
        instance: Option<Obj<'p>>,
        owner: Option<Obj<'p>>,
    ) -> PyResult<Obj<'p>> {
        if instance.is_some() {
            return Ok(wrap_pyfunction!(reject_instance, py)?.into_any());
        }
        py.import("functools")?
            .call_method1("partial", (wrap_pyfunction!(partial, py)?, owner))
    }
}

#[pyfunction(signature=(**kwargs))]
fn reject_instance(kwargs: Option<Dict<'_>>) -> PyResult<()> {
    let _ = kwargs;
    Err(PyTypeError::new_err(
        "partial can only be called on Operator classes, not Tasks themselves",
    ))
}

// Explicit values take precedence over DAG defaults, then provider signature
// defaults and finally SDK defaults. Provider-only arguments wait for unmap.
fn fill_defaults<'p>(class: &Obj<'p>, options: &Dict<'p>, defaults: Obj<'p>) -> PyResult<()> {
    let py = class.py();
    let module = py.import(MODULE_PATH)?;
    let base = module.getattr("BaseOperator")?;
    let names = base
        .getattr("__init__")?
        .getattr("_BaseOperatorMeta__param_names")?;
    for (name, value) in defaults.cast::<PyDict>()?.iter() {
        if names.contains(&name)? {
            options.call_method1("setdefault", (name, value))?;
        }
    }
    let sdk = module.getattr("OPERATOR_DEFAULTS")?;
    let inspect = py.import("inspect")?;
    let empty = inspect.getattr("Parameter")?.getattr("empty")?;
    for item in class.call_method0("mro")?.try_iter()? {
        let provider = item?;
        if provider.is(&base) {
            break;
        }
        let init = provider
            .getattr("__dict__")?
            .call_method1("get", ("__init__",))?;
        if init.is_none() {
            continue;
        }
        let params = inspect
            .call_method1("signature", (provider.getattr("__init__")?,))?
            .getattr("parameters")?;
        for param in params.call_method0("values")?.try_iter()? {
            let param = param?;
            let name = param.getattr("name")?;
            let default = param.getattr("default")?;
            if sdk.contains(&name)? && !default.is(&empty) {
                options.call_method1("setdefault", (name, default))?;
            }
        }
    }
    for (name, value) in sdk.cast::<PyDict>()?.iter() {
        options.call_method1("setdefault", (name, value))?;
    }
    Ok(())
}

#[pyfunction(signature=(operator_class,/,*,task_id,dag=None,task_group=None,params=None,**kwargs))]
fn partial<'p>(
    operator_class: Obj<'p>,
    mut task_id: Obj<'p>,
    dag: Option<Obj<'p>>,
    task_group: Option<Obj<'p>>,
    params: Option<Obj<'p>>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<Obj<'p>> {
    let py = operator_class.py();
    let opts = kwargs.unwrap_or_else(|| PyDict::new(py));
    let mapping = py.import("airflow.sdk.definitions.mappedoperator")?;
    mapping.call_method1(
        "validate_mapping_kwargs",
        (&operator_class, "partial", &opts),
    )?;
    let (dag, group) = context(
        py,
        dag.unwrap_or_else(|| py.None().into_bound(py)),
        task_group.unwrap_or_else(|| py.None().into_bound(py)),
    )?;
    if group.is_truthy()? {
        task_id = group.call_method1("child_id", (task_id,))?;
    }
    let (defaults, params) = get_merged_defaults(
        dag.clone(),
        group.clone(),
        params.unwrap_or_else(|| py.None().into_bound(py)),
        opts.call_method1("pop", ("default_args", py.None()))?,
    )?;
    opts.set_item("task_id", &task_id)?;
    opts.set_item("dag", &dag)?;
    opts.set_item("task_group", group)?;
    fill_defaults(&operator_class, &opts, defaults)?;
    if opts.contains("task_concurrency")? {
        return Err(PyTypeError::new_err(
            "unexpected argument: task_concurrency",
        ));
    }
    let default_zone = py.import(MODULE_PATH)?.getattr("_default_timezone")?;
    for key in ["start_date", "end_date"] {
        if let Some(value) = opts.get_item(key)?
            && value.is_truthy()?
        {
            opts.set_item(key, utc_date(value, &default_zone)?)?;
        }
    }
    if opts.as_any().get_item("pool_slots")?.lt(1)? {
        let suffix = if dag.is_truthy()? {
            format!(" in dag {}", dag.getattr("dag_id")?)
        } else {
            String::new()
        };
        return Err(PyValueError::new_err(format!(
            "pool slots for {task_id}{suffix} cannot be less than 1"
        )));
    }
    let base = py.import(MODULE_PATH)?.getattr("BaseOperator")?;
    for key in ["retries", "retry_delay", "max_retry_delay"] {
        let value = opts.call_method1("get", (key,))?;
        if key != "retries" || value.is_truthy()? {
            opts.set_item(key, base.call_method1(format!("_convert_{key}"), (value,))?)?;
        }
    }
    let collection = py.import("collections.abc")?.getattr("Collection")?;
    for kind in ["execute", "failure", "success", "retry", "skipped"] {
        let key = format!("on_{kind}_callback");
        let callback = opts.call_method1("get", (&key,))?;
        let callbacks = if !callback.is_truthy()? {
            PyList::empty(py).into_any()
        } else if callback.is_instance(&collection)? {
            py.import("builtins")?.getattr("list")?.call1((callback,))?
        } else {
            PyList::new(py, [callback])?.into_any()
        };
        opts.set_item(key, callbacks)?;
    }
    let args = PyDict::new(py);
    args.set_item("operator_class", operator_class)?;
    args.set_item("kwargs", opts)?;
    args.set_item("params", params)?;
    mapping.getattr("OperatorPartial")?.call((), Some(&args))
}
