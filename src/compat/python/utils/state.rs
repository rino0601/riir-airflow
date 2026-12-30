use std::sync::OnceLock;

use pyo3::exceptions::{PyAttributeError, PyDeprecationWarning};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFrozenSet, PyModule, PyString, PyTuple};

pub const MODULE_PATH: &str = "airflow.utils.state";

static STATE_MODULE: OnceLock<Py<PyModule>> = OnceLock::new();

const CALLBACK_STATES: &[(&str, &str)] = &[
    ("SCHEDULED", "scheduled"),
    ("PENDING", "pending"),
    ("QUEUED", "queued"),
    ("RUNNING", "running"),
    ("SUCCESS", "success"),
    ("FAILED", "failed"),
];

const TERMINAL_TI_STATES: &[(&str, &str)] = &[
    ("SUCCESS", "success"),
    ("FAILED", "failed"),
    ("SKIPPED", "skipped"),
    ("UPSTREAM_FAILED", "upstream_failed"),
    ("REMOVED", "removed"),
];

const INTERMEDIATE_TI_STATES: &[(&str, &str)] = &[
    ("SCHEDULED", "scheduled"),
    ("QUEUED", "queued"),
    ("RESTARTING", "restarting"),
    ("UP_FOR_RETRY", "up_for_retry"),
    ("UP_FOR_RESCHEDULE", "up_for_reschedule"),
    ("DEFERRED", "deferred"),
    ("AWAITING_INPUT", "awaiting_input"),
];

const TASK_INSTANCE_STATES: &[(&str, &str)] = &[
    ("REMOVED", "removed"),
    ("SCHEDULED", "scheduled"),
    ("QUEUED", "queued"),
    ("RUNNING", "running"),
    ("SUCCESS", "success"),
    ("RESTARTING", "restarting"),
    ("FAILED", "failed"),
    ("UP_FOR_RETRY", "up_for_retry"),
    ("UP_FOR_RESCHEDULE", "up_for_reschedule"),
    ("UPSTREAM_FAILED", "upstream_failed"),
    ("SKIPPED", "skipped"),
    ("DEFERRED", "deferred"),
    ("AWAITING_INPUT", "awaiting_input"),
];

const DAG_RUN_STATES: &[(&str, &str)] = &[
    ("QUEUED", "queued"),
    ("RUNNING", "running"),
    ("SUCCESS", "success"),
    ("FAILED", "failed"),
];

const DAG_SCHEDULING_STATES: &[(&str, &str)] = &[
    ("ACTIVE", "active"),
    ("DRAINING", "draining"),
    ("PAUSED", "paused"),
];

const STATE_COLORS: &[(&str, &str)] = &[
    ("QUEUED", "gray"),
    ("RUNNING", "lime"),
    ("SUCCESS", "green"),
    ("RESTARTING", "violet"),
    ("FAILED", "red"),
    ("UP_FOR_RETRY", "gold"),
    ("UP_FOR_RESCHEDULE", "turquoise"),
    ("UPSTREAM_FAILED", "orange"),
    ("SKIPPED", "hotpink"),
    ("REMOVED", "lightgrey"),
    ("SCHEDULED", "tan"),
    ("DEFERRED", "mediumpurple"),
    ("AWAITING_INPUT", "darkorange"),
];

struct EnumSpec {
    name: &'static str,
    members: &'static [(&'static str, &'static str)],
}

const ENUMS: &[EnumSpec] = &[
    EnumSpec {
        name: "CallbackState",
        members: CALLBACK_STATES,
    },
    EnumSpec {
        name: "TerminalTIState",
        members: TERMINAL_TI_STATES,
    },
    EnumSpec {
        name: "IntermediateTIState",
        members: INTERMEDIATE_TI_STATES,
    },
    EnumSpec {
        name: "TaskInstanceState",
        members: TASK_INSTANCE_STATES,
    },
    EnumSpec {
        name: "DagRunState",
        members: DAG_RUN_STATES,
    },
    EnumSpec {
        name: "DagSchedulingState",
        members: DAG_SCHEDULING_STATES,
    },
];

fn create_enum<'py>(py: Python<'py>, spec: &EnumSpec) -> PyResult<Bound<'py, PyAny>> {
    let members = PyDict::new(py);
    for (name, value) in spec.members {
        members.set_item(name, value)?;
    }
    let options = PyDict::new(py);
    options.set_item("type", py.get_type::<PyString>())?;
    options.set_item("module", MODULE_PATH)?;
    options.set_item("qualname", spec.name)?;
    let class = py
        .import("enum")?
        .getattr("Enum")?
        .call((spec.name, members), Some(&options))?;
    class.setattr("__str__", py.get_type::<PyString>().getattr("__str__")?)?;
    Ok(class)
}

fn member<'py>(class: &Bound<'py, PyAny>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    class.getattr(name)
}

fn members<'py>(
    class: &Bound<'py, PyAny>,
    names: &[(&str, &str)],
) -> PyResult<Vec<Bound<'py, PyAny>>> {
    names.iter().map(|(name, _)| member(class, name)).collect()
}

#[pyfunction]
fn state_color(class: &Bound<'_, PyAny>, state: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    Ok(class
        .getattr("state_color")?
        .call_method1("get", (state, "white"))?
        .unbind())
}

#[pyfunction]
fn state_color_fg(class: &Bound<'_, PyAny>, state: &Bound<'_, PyAny>) -> PyResult<&'static str> {
    let color = class.call_method1("color", (state,))?.str()?;
    Ok(if color == "green" || color == "red" {
        "white"
    } else {
        "black"
    })
}

#[pyfunction(pass_module)]
fn state_getattr(module: &Bound<'_, PyModule>, name: &str) -> PyResult<Py<PyAny>> {
    let py = module.py();
    if name != "JobState" {
        return Err(PyAttributeError::new_err(format!(
            "module '{MODULE_PATH}' has no attribute '{name}'"
        )));
    }
    py.import("warnings")?.call_method1(
        "warn",
        (
            "The `airflow.utils.state.JobState` attribute is deprecated and will be removed in a future version. Please use `airflow.jobs.job.JobState` instead.",
            py.get_type::<PyDeprecationWarning>(),
            2,
        ),
    )?;
    Ok(module.getattr("_JobState")?.unbind())
}

fn create_state<'py>(
    py: Python<'py>,
    module: &Bound<'_, PyModule>,
    task: &Bound<'py, PyAny>,
    dag_run: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let attrs = PyDict::new(py);
    attrs.set_item("__module__", MODULE_PATH)?;
    attrs.set_item("__qualname__", "State")?;
    attrs.set_item(
        "__doc__",
        "Static class with task instance state constants and color methods to avoid hard-coding.",
    )?;

    for (name, member_name) in [
        ("SUCCESS", "SUCCESS"),
        ("RUNNING", "RUNNING"),
        ("FAILED", "FAILED"),
        ("REMOVED", "REMOVED"),
        ("SCHEDULED", "SCHEDULED"),
        ("QUEUED", "QUEUED"),
        ("RESTARTING", "RESTARTING"),
        ("UP_FOR_RETRY", "UP_FOR_RETRY"),
        ("UP_FOR_RESCHEDULE", "UP_FOR_RESCHEDULE"),
        ("UPSTREAM_FAILED", "UPSTREAM_FAILED"),
        ("SKIPPED", "SKIPPED"),
        ("DEFERRED", "DEFERRED"),
        ("AWAITING_INPUT", "AWAITING_INPUT"),
    ] {
        attrs.set_item(name, member(task, member_name)?)?;
    }
    attrs.set_item("NONE", py.None())?;

    attrs.set_item(
        "finished_dr_states",
        PyFrozenSet::new(py, members(dag_run, &DAG_RUN_STATES[2..])?)?,
    )?;
    attrs.set_item(
        "unfinished_dr_states",
        PyFrozenSet::new(py, members(dag_run, &DAG_RUN_STATES[..2])?)?,
    )?;

    let mut task_states = vec![py.None().into_bound(py)];
    task_states.extend(members(task, TASK_INSTANCE_STATES)?);
    attrs.set_item("task_states", PyTuple::new(py, task_states)?)?;
    attrs.set_item(
        "dag_states",
        PyTuple::new(
            py,
            [
                member(dag_run, "QUEUED")?,
                member(dag_run, "SUCCESS")?,
                member(dag_run, "RUNNING")?,
                member(dag_run, "FAILED")?,
            ],
        )?,
    )?;

    let colors = PyDict::new(py);
    colors.set_item(py.None(), "lightblue")?;
    for (name, color) in STATE_COLORS {
        colors.set_item(member(task, name)?, color)?;
    }
    attrs.set_item("state_color", colors)?;

    let builtins = py.import("builtins")?;
    let classmethod = builtins.getattr("classmethod")?;
    attrs.set_item(
        "color",
        classmethod.call1((wrap_pyfunction!(state_color, module)?,))?,
    )?;
    attrs.set_item(
        "color_fg",
        classmethod.call1((wrap_pyfunction!(state_color_fg, module)?,))?,
    )?;

    attrs.set_item(
        "finished",
        PyFrozenSet::new(
            py,
            [
                member(task, "SUCCESS")?,
                member(task, "FAILED")?,
                member(task, "SKIPPED")?,
                member(task, "UPSTREAM_FAILED")?,
                member(task, "REMOVED")?,
            ],
        )?,
    )?;
    let mut unfinished = vec![py.None().into_bound(py)];
    for name in [
        "SCHEDULED",
        "QUEUED",
        "RUNNING",
        "RESTARTING",
        "UP_FOR_RETRY",
        "UP_FOR_RESCHEDULE",
        "DEFERRED",
        "AWAITING_INPUT",
    ] {
        unfinished.push(member(task, name)?);
    }
    attrs.set_item("unfinished", PyFrozenSet::new(py, unfinished)?)?;
    attrs.set_item(
        "failed_states",
        PyFrozenSet::new(
            py,
            [member(task, "FAILED")?, member(task, "UPSTREAM_FAILED")?],
        )?,
    )?;
    attrs.set_item(
        "success_states",
        PyFrozenSet::new(py, [member(task, "SUCCESS")?, member(task, "SKIPPED")?])?,
    )?;
    attrs.set_item(
        "adoptable_states",
        PyFrozenSet::new(
            py,
            [
                member(task, "QUEUED")?,
                member(task, "RUNNING")?,
                member(task, "RESTARTING")?,
            ],
        )?,
    )?;

    Ok(builtins.getattr("type")?.call1(("State", (), attrs))?)
}

pub fn module<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyModule>> {
    if let Some(module) = STATE_MODULE.get() {
        return Ok(module.bind(py).clone());
    }
    let module = create_module(py)?;
    let cached = STATE_MODULE.get_or_init(|| module.clone().unbind());
    Ok(cached.bind(py).clone())
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.setattr("__doc__", "Airflow task and DAG run states.")?;
    for spec in ENUMS {
        module.setattr(spec.name, create_enum(py, spec)?)?;
    }
    let job = EnumSpec {
        name: "JobState",
        members: &[
            ("RUNNING", "running"),
            ("SUCCESS", "success"),
            ("RESTARTING", "restarting"),
            ("FAILED", "failed"),
        ],
    };
    module.setattr("_JobState", create_enum(py, &job)?)?;
    let task = module.getattr("TaskInstanceState")?;
    let dag_run = module.getattr("DagRunState")?;
    let state = create_state(py, module, &task, &dag_run)?;
    module.setattr("State", state)?;
    module.setattr("__getattr__", wrap_pyfunction!(state_getattr, module)?)?;
    Ok(())
}
