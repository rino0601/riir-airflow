use std::sync::OnceLock;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyModule};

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

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    // Let typing create the protocol and its descriptors with Python semantics.
    py.run(
        c"
from __future__ import annotations
from typing import Any, Protocol

class DiscoverableHook(Protocol):
    \"\"\"Optional metadata and connection-form customizations recognized by provider discovery.

    Declare the connection type and ID attributes to associate a connection with a hook.
    Declare form customization methods on each hook class that contributes customizations.
    \"\"\"

    conn_name_attr: str
    default_conn_name: str
    conn_type: str
    hook_name: str

    @staticmethod
    def get_connection_form_widgets() -> dict[str, Any]:
        \"\"\"Return widgets for the hook's extra connection fields.\"\"\"
        ...

    @staticmethod
    def get_ui_field_behaviour() -> dict[str, Any]:
        \"\"\"Return connection form customizations for this hook type.\"\"\"
        ...
",
        Some(&module.dict()),
        None,
    )?;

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
