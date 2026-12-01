use std::sync::OnceLock;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyList, PyModule, PyString, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.context";

const DAG_ID_ENV: &str = "_AIRFLOW_PARSING_CONTEXT_DAG_ID";
const TASK_ID_ENV: &str = "_AIRFLOW_PARSING_CONTEXT_TASK_ID";
const NO_CONTEXT: &str = "Current context was requested but no context was found! Are you running within an Airflow task?";

static CONTEXT_MODULE: OnceLock<Py<PyModule>> = OnceLock::new();

const CONTEXT_KEYS: &[(&str, &str)] = &[
    ("conn", "Any"),
    ("dag", "DAG"),
    ("dag_run", "DagRunProtocol"),
    ("data_interval_end", "NotRequired[DateTime | None]"),
    ("data_interval_start", "NotRequired[DateTime | None]"),
    ("outlet_events", "OutletEventAccessorsProtocol"),
    ("ds", "str"),
    ("ds_nodash", "str"),
    ("expanded_ti_count", "NotRequired[int | None]"),
    ("exception", "NotRequired[None | str | BaseException]"),
    ("inlets", "list"),
    ("inlet_events", "InletEventsAccessors"),
    ("logical_date", "DateTime"),
    ("loop", "LoopContextAccessor"),
    ("macros", "Any"),
    ("map_index_template", "NotRequired[str | None]"),
    ("outlets", "list"),
    ("params", "dict[str, Any]"),
    ("partition_key", "NotRequired[str | None]"),
    ("partition_date", "NotRequired[DateTime | None]"),
    (
        "prev_data_interval_start_success",
        "NotRequired[DateTime | None]",
    ),
    (
        "prev_data_interval_end_success",
        "NotRequired[DateTime | None]",
    ),
    ("prev_start_date_success", "NotRequired[DateTime | None]"),
    ("prev_end_date_success", "NotRequired[DateTime | None]"),
    ("reason", "NotRequired[str | None]"),
    ("run_id", "str"),
    ("task", "BaseOperator | Operator"),
    ("task_reschedule_count", "int"),
    ("task_instance", "RuntimeTaskInstanceProtocol"),
    ("task_instance_key_str", "str"),
    ("task_state_store", "TaskStateStoreAccessor"),
    ("asset_state_store", "AssetStateStoreAccessors"),
    ("templates_dict", "NotRequired[dict[str, Any] | None]"),
    ("test_mode", "bool"),
    ("ti", "RuntimeTaskInstanceProtocol"),
    ("triggering_asset_events", "Any"),
    ("try_number", "NotRequired[int | None]"),
    ("ts", "str"),
    ("ts_nodash", "str"),
    ("ts_nodash_with_tz", "str"),
    ("var", "Any"),
];

fn kwargs<'py>(
    py: Python<'py>,
    items: &[(&str, Bound<'py, PyAny>)],
) -> PyResult<Bound<'py, PyDict>> {
    let kwargs = PyDict::new(py);
    for (name, value) in items {
        kwargs.set_item(name, value)?;
    }
    Ok(kwargs)
}

fn module_attr<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import(MODULE_PATH)?.getattr(name)
}

fn create_context_class(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let typing = py.import("typing")?;
    let forward_ref = typing.getattr("ForwardRef")?;
    let module_name = MODULE_PATH.into_pyobject(py)?.into_any();
    let annotations = PyDict::new(py);
    for (name, annotation) in CONTEXT_KEYS {
        let reference = forward_ref.call(
            (annotation,),
            Some(&kwargs(py, &[("module", module_name.clone())])?),
        )?;
        annotations.set_item(name, reference)?;
    }
    let context = typing.getattr("TypedDict")?.call(
        ("Context", annotations),
        Some(&kwargs(
            py,
            &[("total", PyBool::new(py, false).to_owned().into_any())],
        )?),
    )?;
    context.setattr("__module__", MODULE_PATH)?;
    context.setattr("__doc__", "Jinja2 template context for task rendering.")?;
    Ok(context)
}

fn create_parsing_context_class(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let typing = py.import("typing")?;
    let fields = PyList::new(
        py,
        [
            PyTuple::new(py, ["dag_id", "str | None"])?,
            PyTuple::new(py, ["task_id", "str | None"])?,
        ],
    )?;
    let parsing = typing
        .getattr("NamedTuple")?
        .call1(("AirflowParsingContext", fields))?;
    parsing.setattr("__module__", MODULE_PATH)?;
    parsing.setattr(
        "__doc__",
        "Context of parsing for the Dag.\n\nIf these values are not None, they will contain the specific Dag and Task ID that Airflow is requesting to\nexecute. You can use these for optimizing dynamically generated Dag files.\n\nYou can obtain the current values via :py:func:`.get_parsing_context`.\n",
    )?;
    Ok(parsing)
}

#[pyfunction(signature = (context, *args, **kwargs))]
fn context_merge(
    py: Python<'_>,
    context: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let target = if context.is_truthy()? {
        context.clone()
    } else {
        module_attr(py, "Context")?.call0()?
    };
    target.call_method("update", args, None)?;
    if let Some(kwargs) = kwargs {
        target.call_method1("update", (kwargs,))?;
    }
    Ok(())
}

#[pyfunction]
fn get_current_context(py: Python<'_>) -> PyResult<Py<PyAny>> {
    let stack = py
        .import("airflow.sdk.definitions._internal.contextmanager")?
        .getattr("_CURRENT_CONTEXT")?;
    if !stack.is_truthy()? {
        return Err(PyRuntimeError::new_err(NO_CONTEXT));
    }
    Ok(stack.get_item(-1)?.unbind())
}

#[pyfunction]
fn get_parsing_context(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let environ = py.import("os")?.getattr("environ")?;
    let dag_id = environ.call_method1("get", (DAG_ID_ENV,))?;
    let task_id = environ.call_method1("get", (TASK_ID_ENV,))?;
    module_attr(py, "AirflowParsingContext")?.call1((dag_id, task_id))
}

fn render_template_impl<'py>(
    py: Python<'py>,
    template: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
    native: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let copied = py.import("copy")?.call_method1("copy", (context,))?;
    let env = template.getattr("environment")?;
    let template_globals = template.getattr("globals")?;
    if template_globals.is_truthy()? {
        let additions = PyDict::new(py);
        for item in template_globals.call_method0("items")?.try_iter()? {
            let (key, value) = item?.extract::<(Py<PyAny>, Py<PyAny>)>()?;
            if !copied.contains(&key)? {
                additions.set_item(key, value)?;
            }
        }
        copied.call_method1("update", (additions,))?;
    }

    let render_context = env.getattr("context_class")?.call1((
        env.clone(),
        copied,
        template.getattr("name")?,
        template.getattr("blocks")?,
    ))?;
    let nodes = match template.call_method1("root_render_func", (render_context,)) {
        Ok(nodes) => nodes,
        Err(error) => {
            return match env.call_method0("handle_exception") {
                Err(handled) => Err(handled),
                Ok(_) => Err(error),
            };
        }
    };
    if native {
        py.import("jinja2.nativetypes")?
            .getattr("native_concat")?
            .call1((nodes,))
    } else {
        PyString::new(py, "").call_method1("join", (nodes,))
    }
}

#[pyfunction(signature = (template, context, *, native))]
fn render_template<'py>(
    py: Python<'py>,
    template: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
    native: bool,
) -> PyResult<Bound<'py, PyAny>> {
    render_template_impl(py, template, context, native)
}

#[pyfunction]
fn render_template_as_native<'py>(
    py: Python<'py>,
    template: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    render_template_impl(py, template, context, true)
}

#[pyfunction]
fn render_template_to_string<'py>(
    py: Python<'py>,
    template: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    render_template_impl(py, template, context, false)
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    let context = create_context_class(py)?;
    let known_keys = py
        .import("builtins")?
        .getattr("set")?
        .call1((context.getattr("__annotations__")?.call_method0("keys")?,))?;
    known_keys.call_method1("remove", ("loop",))?;

    module.add("Context", context)?;
    module.add("KNOWN_CONTEXT_KEYS", known_keys)?;
    module.add("context_merge", wrap_pyfunction!(context_merge, &module)?)?;
    module.add(
        "get_current_context",
        wrap_pyfunction!(get_current_context, &module)?,
    )?;
    module.add("AirflowParsingContext", create_parsing_context_class(py)?)?;
    module.add(DAG_ID_ENV, DAG_ID_ENV)?;
    module.add(TASK_ID_ENV, TASK_ID_ENV)?;
    module.add(
        "get_parsing_context",
        wrap_pyfunction!(get_parsing_context, &module)?,
    )?;
    module.add(
        "render_template",
        wrap_pyfunction!(render_template, &module)?,
    )?;
    module.add(
        "render_template_as_native",
        wrap_pyfunction!(render_template_as_native, &module)?,
    )?;
    module.add(
        "render_template_to_string",
        wrap_pyfunction!(render_template_to_string, &module)?,
    )?;
    Ok(module)
}

pub fn module<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyModule>> {
    if let Some(module) = CONTEXT_MODULE.get() {
        return Ok(module.bind(py).clone());
    }
    let module = create_module(py)?;
    let cached = CONTEXT_MODULE.get_or_init(|| module.clone().unbind());
    Ok(cached.bind(py).clone())
}
