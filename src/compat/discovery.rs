use crate::dag_discovery::{Error, discover};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::path::PathBuf;
use std::rc::Rc;

impl From<Error> for PyErr {
    fn from(error: Error) -> Self {
        match error {
            Error::Read(e) => e.into(),
            Error::Loop(path) => pyo3::exceptions::PyRuntimeError::new_err(format!(
                "Repeated DAG directory {}",
                path.display()
            )),
            Error::Pattern(message) => PyValueError::new_err(message),
        }
    }
}

pub(super) fn files(
    py: Python<'_>,
    root: &std::path::Path,
    regexp: bool,
) -> PyResult<Vec<PathBuf>> {
    discover::<PyErr>(root, regexp, |pattern| {
        let re = py.import("re")?;
        let compiled = match re.call_method1("compile", (pattern,)) {
            Ok(value) => value,
            Err(e) if e.is_instance(py, &re.getattr("error")?) => return Ok(None),
            Err(e) => return Err(e),
        };
        let base = root;
        Ok(Some(Rc::new(move |path, _| {
            let relative = path.strip_prefix(base).unwrap_or(path);
            Ok((!compiled
                .call_method1("search", (relative.as_os_str(),))?
                .is_none())
            .then_some(true))
        })))
    })
}
