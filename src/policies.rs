use std::sync::OnceLock;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PySet, PyString, PyTuple};

pub const MODULE_PATH: &str = "airflow.policies";
const PROJECT: &str = "airflow.policy";
static POLICIES_MODULE: OnceLock<Py<PyModule>> = OnceLock::new();

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    if let Some(module) = POLICIES_MODULE.get() {
        return Ok(module.bind(py).clone());
    }
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(POLICIES_MODULE
        .get_or_init(|| module.unbind())
        .bind(py)
        .clone())
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let pluggy = py.import("pluggy")?;
    module.add(
        "local_settings_hookspec",
        pluggy.getattr("HookspecMarker")?.call1((PROJECT,))?,
    )?;
    module.add(
        "hookimpl",
        pluggy.getattr("HookimplMarker")?.call1((PROJECT,))?,
    )?;
    module.add("__all__", vec!["hookimpl"])?;
    module.add_function(wrap_pyfunction!(make_plugin_from_local_settings, module)?)?;
    module.add_function(wrap_pyfunction!(_default_import_timeout, module)?)?;
    module.add_function(wrap_pyfunction!(_default_context_vars, module)?)?;

    // Pluggy reads __code__ to determine which positional arguments to pass.
    // Keep Python functions at that boundary and implement the defaults in Rust.
    py.run(
        c"
from __future__ import annotations

@local_settings_hookspec
def task_policy(task) -> None:
    \"\"\"Alter a loaded task or raise AirflowClusterPolicyViolation to reject it.\"\"\"

@local_settings_hookspec
def dag_policy(dag) -> None:
    \"\"\"Alter a loaded DAG or raise AirflowClusterPolicyViolation to reject it.\"\"\"

@local_settings_hookspec
def task_instance_mutation_hook(task_instance: TaskInstance, dag_run: DagRun | None) -> None:
    \"\"\"Alter a task instance before scheduling.

    The scheduler prohibits commits during this hook. Use the supplied dag_run,
    which can be None, without opening a new database session.
    \"\"\"

@local_settings_hookspec
def pod_mutation_hook(pod) -> None:
    \"\"\"Alter a Kubernetes pod before scheduling it.\"\"\"

@local_settings_hookspec(firstresult=True)
def get_airflow_context_vars(context) -> dict[str, str]:
    \"\"\"Supply extra environment variables for a task context.\"\"\"

@local_settings_hookspec(firstresult=True)
def get_dagbag_import_timeout(dag_file_path: str) -> int | float:
    \"\"\"Return the parsing timeout for a DAG file. Non-positive values disable it.\"\"\"

class DefaultPolicy:
    @staticmethod
    @hookimpl
    def get_airflow_context_vars(context):
        return _default_context_vars()

    @staticmethod
    @hookimpl
    def get_dagbag_import_timeout(dag_file_path: str):
        return _default_import_timeout()
",
        Some(&module.dict()),
        None,
    )
}

#[pyfunction]
fn _default_import_timeout(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("airflow.configuration")?
        .getattr("conf")?
        .call_method1("getfloat", ("core", "DAGBAG_IMPORT_TIMEOUT"))
}

#[pyfunction]
fn _default_context_vars(py: Python<'_>) -> Bound<'_, PyDict> {
    PyDict::new(py)
}

#[pyfunction(pass_module)]
fn make_plugin_from_local_settings<'py>(
    pymodule: &Bound<'py, PyModule>,
    pm: &Bound<'py, PyAny>,
    module: &Bound<'py, PyAny>,
    names: &Bound<'py, PySet>,
) -> PyResult<Bound<'py, PySet>> {
    let py = pm.py();
    let hook = pm.getattr("hook")?;
    let hookimpl = pymodule.getattr("hookimpl")?;
    let inspect = py.import("inspect")?;
    let signature = inspect.getattr("signature")?;
    let empty = inspect.getattr("Parameter")?.getattr("empty")?;
    let builtins = py.import("builtins")?;
    let staticmethod = builtins.getattr("staticmethod")?;
    let methods = PyDict::new(py);
    let registered = PySet::empty(py)?;

    for name in names {
        let name = name.cast_into::<PyString>()?;
        if !hook.hasattr(&name)? {
            continue;
        }
        let mut policy = module.getattr(&name)?;
        if !policy.is_truthy()? {
            continue;
        }

        let local_parameters = signature.call1((&policy,))?.getattr("parameters")?;
        let spec_parameters = signature
            .call1((pymodule.getattr(&name)?,))?
            .getattr("parameters")?;
        // Pluggy omits defaulted parameters and validates names. Local settings
        // use positional calls, so a shim forwards the leading spec arguments.
        for parameter in local_parameters.try_iter()? {
            let parameter = parameter?;
            if !spec_parameters.contains(&parameter)?
                || !local_parameters
                    .get_item(&parameter)?
                    .getattr("default")?
                    .is(&empty)
            {
                let arguments = spec_parameters
                    .try_iter()?
                    .map(|argument| argument?.extract::<String>())
                    .collect::<PyResult<Vec<_>>>()?;
                policy = positional_shim(py, &policy, &arguments, local_parameters.len()?)?;
                break;
            }
        }
        let kwargs = PyDict::new(py);
        kwargs.set_item("specname", &name)?;
        let implementation = hookimpl.call((&policy,), Some(&kwargs))?;
        methods.set_item(&name, staticmethod.call1((implementation,))?)?;
        registered.add(name)?;
    }

    if !registered.is_empty() {
        methods.set_item("__module__", MODULE_PATH)?;
        let plugin = builtins.getattr("type")?.call1((
            "AirflowLocalSettingsPolicy",
            PyTuple::empty(py),
            methods,
        ))?;
        pm.call_method1("register", (plugin,))?;
    }
    Ok(registered)
}

fn positional_shim<'py>(
    py: Python<'py>,
    target: &Bound<'py, PyAny>,
    arguments: &[String],
    arity: usize,
) -> PyResult<Bound<'py, PyAny>> {
    let scope = PyDict::new(py);
    scope.set_item("__name__", MODULE_PATH)?;
    scope.set_item("_target", target)?;
    let parameters = arguments.join(", ");
    let forwarded = arguments[..arity.min(arguments.len())].join(", ");
    let source = std::ffi::CString::new(format!(
        "def policy({parameters}):\n    return _target({forwarded})\n"
    ))?;
    py.run(&source, Some(&scope), None)?;
    scope.get_item("policy")?.ok_or_else(|| {
        pyo3::exceptions::PyRuntimeError::new_err("Failed to define a local settings policy shim")
    })
}
