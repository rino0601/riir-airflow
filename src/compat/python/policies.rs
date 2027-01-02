use std::sync::OnceLock;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PySet, PyString, PyTuple};

pub const MODULE_PATH: &str = "airflow.policies";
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
    let hookspec = pluggy
        .getattr("HookspecMarker")?
        .call1(("airflow.policy",))?;
    let hookimpl = pluggy
        .getattr("HookimplMarker")?
        .call1(("airflow.policy",))?;
    module.add("local_settings_hookspec", &hookspec)?;
    module.add("hookimpl", &hookimpl)?;
    module.add_function(wrap_pyfunction!(make_plugin_from_local_settings, module)?)?;

    let builtins = py.import("builtins")?;
    let staticmethod = builtins.getattr("staticmethod")?;
    let first = PyDict::new(py);
    first.set_item("firstresult", true)?;
    let first_result = hookspec.call((), Some(&first))?;
    for (name, args, result, marker) in [
        ("task_policy", &[("task", "")][..], "None", &hookspec),
        ("dag_policy", &[("dag", "")], "None", &hookspec),
        (
            "task_instance_mutation_hook",
            &[
                ("task_instance", "TaskInstance"),
                ("dag_run", "DagRun | None"),
            ],
            "None",
            &hookspec,
        ),
        ("pod_mutation_hook", &[("pod", "")], "None", &hookspec),
        (
            "get_airflow_context_vars",
            &[("context", "")],
            "dict[str, str]",
            &first_result,
        ),
        (
            "get_dagbag_import_timeout",
            &[("dag_file_path", "str")],
            "int | float",
            &first_result,
        ),
    ] {
        let spec = crate::compat::hookspec::callable(py, MODULE_PATH, name, args, result)?;
        module.add(name, marker.call1((staticmethod.call1((spec,))?,))?)?;
    }

    let signature = py.import("inspect")?.getattr("signature")?;
    let wrapper = py.import("wrapt")?.getattr("FunctionWrapper")?;
    let defaults = PyDict::new(py);
    defaults.set_item("__module__", MODULE_PATH)?;
    for (name, target) in [
        (
            "get_airflow_context_vars",
            wrap_pyfunction!(_default_context_vars, module)?,
        ),
        (
            "get_dagbag_import_timeout",
            wrap_pyfunction!(_default_import_timeout, module)?,
        ),
    ] {
        let spec = module.getattr(name)?;
        let callback = positional_wrapper(
            &wrapper,
            &spec,
            signature.call1((&spec,))?,
            target.as_any(),
            0,
        )?;
        defaults.set_item(name, hookimpl.call1((staticmethod.call1((callback,))?,))?)?;
    }
    let plugin =
        builtins
            .getattr("type")?
            .call1(("DefaultPolicy", PyTuple::empty(py), defaults))?;
    module.add("DefaultPolicy", plugin)?;
    module.setattr("__all__", PyList::new(py, ["hookimpl"])?)?;
    Ok(())
}

#[pyfunction]
fn _default_import_timeout(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    super::configuration::dagbag_import_timeout(py)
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
    let wrapper = py.import("wrapt")?.getattr("FunctionWrapper")?;
    let methods = PyDict::new(py);
    let registered = PySet::empty(py)?;

    for name in names {
        let name = name.cast_into::<PyString>()?;
        if !hook.hasattr(&name)? {
            continue;
        }
        let policy = module.getattr(&name)?;
        if !policy.is_truthy()? {
            continue;
        }

        let local_parameters = signature.call1((&policy,))?.getattr("parameters")?;
        let spec = pymodule.getattr(&name)?;
        let spec_signature = signature.call1((&spec,))?;
        let spec_parameters = spec_signature.getattr("parameters")?;
        let mut needs_wrapper = false;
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
                needs_wrapper = true;
                break;
            }
        }
        let kwargs = PyDict::new(py);
        kwargs.set_item("specname", &name)?;
        let implementation = if needs_wrapper {
            positional_wrapper(
                &wrapper,
                &spec,
                spec_signature,
                &policy,
                local_parameters.len()?,
            )?
        } else {
            policy
        };
        // wrapt proxies writes to the wrapped function. Mark the descriptor
        // itself so the shared hookspec and local callable are left intact.
        let method = staticmethod.call1((implementation,))?;
        methods.set_item(&name, hookimpl.call((&method,), Some(&kwargs))?)?;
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

fn positional_wrapper<'py>(
    wrapper: &Bound<'py, PyAny>,
    spec: &Bound<'py, PyAny>,
    signature: Bound<'py, PyAny>,
    target: &Bound<'py, PyAny>,
    arity: usize,
) -> PyResult<Bound<'py, PyAny>> {
    let py = spec.py();
    let forward = py.import("functools")?.getattr("partial")?.call1((
        wrap_pyfunction!(forward_policy, py)?,
        target,
        signature,
        arity,
    ))?;
    wrapper.call1((spec, forward))
}

#[pyfunction]
fn forward_policy<'py>(
    target: &Bound<'py, PyAny>,
    signature: &Bound<'py, PyAny>,
    arity: usize,
    _wrapped: &Bound<'py, PyAny>,
    _instance: &Bound<'py, PyAny>,
    args: &Bound<'py, PyTuple>,
    kwargs: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    let bound = signature.call_method("bind", args, Some(kwargs))?;
    let positional = bound.getattr("args")?.cast_into::<PyTuple>()?;
    target.call1(positional.get_slice(0, arity))
}

// Load the user extension before DAG imports can modify the search path.
fn local_settings(py: Python<'_>) -> PyResult<Option<Bound<'_, PyAny>>> {
    let sys = py.import("sys")?;
    let path = sys.getattr("path")?.cast_into::<PyList>()?;
    let home: std::path::PathBuf = py
        .import("airflow.configuration")?
        .getattr("AIRFLOW_HOME")?
        .extract()?;
    let config = home.join("config");
    let config = config.to_string_lossy();
    if !path.contains(config.as_ref())? {
        path.append(config.as_ref())?;
    }
    let name = "airflow_local_settings";
    let modules = sys.getattr("modules")?.cast_into::<PyDict>()?;
    if let Some(module) = modules.get_item(name)? {
        return Ok(Some(module));
    }
    let util = py.import("importlib.util")?;
    let spec = util.call_method1("find_spec", (name,))?;
    if spec.is_none() {
        return Ok(None);
    }
    let module = util.call_method1("module_from_spec", (&spec,))?;
    modules.set_item(name, &module)?;
    if let Err(err) = spec
        .getattr("loader")?
        .call_method1("exec_module", (&module,))
    {
        modules.del_item(name)?;
        return Err(err);
    }
    Ok(Some(module))
}

// Airflow initializes its policy manager during activation. Without that
// runtime, bind the same public hooks and policy entry points once.
pub(crate) fn collection_hooks(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    if let Some(settings) = py
        .import("sys")?
        .getattr("modules")?
        .cast::<PyDict>()?
        .get_item("airflow.settings")?
    {
        return settings
            .call_method0("get_policy_plugin_manager")?
            .getattr("hook");
    }
    static MANAGER: pyo3::sync::PyOnceLock<Py<PyAny>> = pyo3::sync::PyOnceLock::new();
    let manager = MANAGER.get_or_try_init(py, || -> PyResult<_> {
        let policies = py.import("airflow.policies")?;
        let manager = py
            .import("pluggy")?
            .call_method1("PluginManager", ("airflow.policy",))?;
        manager.call_method1("add_hookspecs", (&policies,))?;
        manager.call_method1("register", (policies.getattr("DefaultPolicy")?,))?;
        manager.call_method1("load_setuptools_entrypoints", ("airflow.policy",))?;
        // Pluggy calls ordinary hooks in reverse registration order.
        if let Some(module) = local_settings(py)? {
            let exports = if module.hasattr("__all__")? {
                module.getattr("__all__")?
            } else {
                module.getattr("__dict__")?
            };
            let names = PySet::empty(py)?;
            for name in ["dag_policy", "task_policy"] {
                if exports.contains(name)? {
                    names.add(name)?;
                }
            }
            make_plugin_from_local_settings(&policies, &manager, &module, &names)?;
        }
        Ok(manager.unbind())
    })?;
    manager.bind(py).getattr("hook")
}
