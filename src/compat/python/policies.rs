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
        let spec = policy_spec(py, name, args, result)?;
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

// Pluggy 1.7 discovers staticmethod descriptors and reads positional names
// from the unwrapped callable's code metadata, ignoring __signature__.
// Derive both views from one declaration without generating Python bytecode.
fn policy_spec<'py>(
    py: Python<'py>,
    name: &str,
    args: &[(&str, &str)],
    result: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let inspect = py.import("inspect")?;
    let parameter = inspect.getattr("Parameter")?;
    let kind = parameter.getattr("POSITIONAL_OR_KEYWORD")?;
    let parameters = PyList::empty(py);
    let annotations = PyDict::new(py);
    for &(arg, annotation) in args {
        let options = PyDict::new(py);
        if !annotation.is_empty() {
            options.set_item("annotation", annotation)?;
            annotations.set_item(arg, annotation)?;
        }
        parameters.append(parameter.call((arg, &kind), Some(&options))?)?;
    }
    annotations.set_item("return", result)?;
    let options = PyDict::new(py);
    options.set_item("return_annotation", result)?;
    let signature = inspect
        .getattr("Signature")?
        .call((parameters,), Some(&options))?;
    let spec = py
        .import("functools")?
        .getattr("partial")?
        .call1((wrap_pyfunction!(bind_policy, py)?, &signature))?;
    let code = py.import("types")?.getattr("SimpleNamespace")?.call0()?;
    code.setattr("co_argcount", args.len())?;
    code.setattr(
        "co_varnames",
        PyTuple::new(py, args.iter().map(|arg| arg.0))?,
    )?;
    spec.setattr("__code__", code)?;
    spec.setattr("__defaults__", py.None())?;
    spec.setattr("__signature__", signature)?;
    spec.setattr("__annotations__", annotations)?;
    spec.setattr("__name__", name)?;
    spec.setattr("__qualname__", name)?;
    spec.setattr("__module__", MODULE_PATH)?;
    Ok(spec)
}

#[pyfunction(signature = (signature, /, *args, **kwargs))]
fn bind_policy(
    signature: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    signature.call_method("bind", args, kwargs)?;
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
        Ok(manager.unbind())
    })?;
    manager.bind(py).getattr("hook")
}
