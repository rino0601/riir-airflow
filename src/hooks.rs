pub(crate) mod sdk;

use std::sync::OnceLock;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyModule, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.hooks.base";

static HOOKS_MODULE: OnceLock<Py<PyModule>> = OnceLock::new();

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    if let Some(module) = HOOKS_MODULE.get() {
        return Ok(module.bind(py).clone());
    }
    let module = PyModule::new(py, MODULE_PATH)?;
    // Resolve Airflow dependencies only after activation installs its finder.
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(HOOKS_MODULE
        .get_or_init(|| module.unbind())
        .bind(py)
        .clone())
}

/// Return widgets for the hook's extra connection fields.
#[pyfunction(name = "get_connection_form_widgets")]
fn _get_connection_form_widgets() {}

/// Return connection form customizations for this hook type.
#[pyfunction(name = "get_ui_field_behaviour")]
fn _get_ui_field_behaviour() {}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let typing = py.import("typing")?;
    let builtins = py.import("builtins")?;
    let staticmethod = builtins.getattr("staticmethod")?;
    let string = builtins.getattr("str")?;

    let widgets = wrap_pyfunction!(_get_connection_form_widgets, module)?;
    let behaviour = wrap_pyfunction!(_get_ui_field_behaviour, module)?;

    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item(
        "__doc__",
        "Optional metadata and connection-form customizations recognized by provider discovery.\n\n    Declare the connection type and ID attributes to associate a connection with a hook.\n    Declare form customization methods on each hook class that contributes customizations.\n    ",
    )?;
    let annotations = PyDict::new(py);
    for name in [
        "conn_name_attr",
        "default_conn_name",
        "conn_type",
        "hook_name",
    ] {
        annotations.set_item(name, &string)?;
    }
    namespace.set_item("__annotations__", annotations)?;
    namespace.set_item(
        "get_connection_form_widgets",
        staticmethod.call1((widgets,))?,
    )?;
    namespace.set_item("get_ui_field_behaviour", staticmethod.call1((behaviour,))?)?;

    let protocol = typing.getattr("Protocol")?;
    let bases = PyTuple::new(py, [&protocol])?;
    let discoverable_hook =
        py.get_type::<PyType>()
            .call1(("DiscoverableHook", bases, namespace))?;
    module.add("DiscoverableHook", discoverable_hook)?;

    // The old path is a deprecated alias of the SDK hook, including for providers
    // that subclass the SDK class and for overrides using its connection methods.
    let imports = PyDict::new(py);
    imports.set_item("BaseHook", "airflow.sdk.bases.hook.BaseHook")?;
    let resolve = py
        .import("airflow.utils.deprecation_tools")?
        .getattr("getattr_with_deprecation")?;
    let getattr = py.import("functools")?.getattr("partial")?.call1((
        resolve,
        imports,
        MODULE_PATH,
        PyDict::new(py),
        "",
    ))?;
    module.add("__getattr__", getattr)
}
