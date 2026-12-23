pub(crate) mod base_executor;

use pyo3::prelude::*;

pub(crate) fn set_process_title(py: Python<'_>, title: &str) -> PyResult<()> {
    #[cfg(target_os = "linux")]
    relocate_environment(py)?;
    let _ = crate::process_title::set_title(title);
    Ok(())
}

#[cfg(target_os = "linux")]
fn relocate_environment(py: Python<'_>) -> PyResult<()> {
    use pyo3::types::{PyBytes, PyDict};
    use std::os::unix::ffi::OsStrExt;
    use std::sync::OnceLock;

    static RELOCATED: OnceLock<()> = OnceLock::new();
    if RELOCATED.get().is_some() {
        return Ok(());
    }
    let os = py.import("os")?;
    let fsdecode = os.getattr("fsdecode")?;
    let live = PyDict::new(py);
    for (key, value) in std::env::vars_os() {
        let key = fsdecode.call1((PyBytes::new(py, key.as_bytes()),))?;
        let value = fsdecode.call1((PyBytes::new(py, value.as_bytes()),))?;
        live.set_item(key, value)?;
    }
    os.getattr("environ")?.call_method1("update", (live,))?;
    RELOCATED.set(()).ok();
    Ok(())
}
