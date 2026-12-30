use pyo3::prelude::*;
use pyo3::types::{PyDict, PyType};

#[pyclass(frozen)]
struct StatField(&'static str);

#[pymethods]
impl StatField {
    fn __call__<'py>(&self, data: &Bound<'py, PyDict>) -> PyResult<Bound<'py, PyAny>> {
        let py = data.py();
        if self.0 != "dev"
            && let Some(value) = data.get_item(self.0)?
        {
            return Ok(value);
        }
        if self.0 == "mtime"
            && let Some(value) = data.get_item("LastModified")?
        {
            return value.call_method0("timestamp");
        }
        if self.0 == "mode" {
            let kind = data.get_item("type")?;
            let link = data
                .get_item("isLink")?
                .map(|v| v.is_truthy())
                .transpose()?
                .unwrap_or(false);
            let mode = crate::storage::file_mode(
                kind.as_ref().and_then(|v| v.extract::<&str>().ok()),
                link,
            );
            return Ok(mode.into_pyobject(py)?.into_any());
        }
        Ok(0u32.into_pyobject(py)?.into_any())
    }
}

pub(crate) fn register_stat_result(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let property = py.import("builtins")?.getattr("property")?;
    let fields = PyDict::new(py);
    fields.set_item("__module__", module.name()?)?;
    for key in ["dev", "size", "gid", "uid", "ino", "nlink", "mtime", "mode"] {
        fields.set_item(format!("st_{key}"), property.call1((StatField(key),))?)?;
    }
    module.add(
        "stat_result",
        py.get_type::<PyType>()
            .call1(("stat_result", (py.get_type::<PyDict>(),), fields))?,
    )
}
