use crate::masking::{Masks, Policy};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PySet, PyString, PyTuple};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

#[pyclass(frozen)]
struct Masker {
    policy: Policy,
    enum_type: Py<PyAny>,
    adapter: Option<Py<PyAny>>,
    masks: Mutex<Masks>,
}

pub(crate) fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, "airflow.sdk.log")?;
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
    Ok(m)
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(mask_secret, m)?)?;
    m.add_function(wrap_pyfunction!(redact, m)?)
}

// Configuration can import user code which itself imports the SDK.
fn masker<'py>(m: &Bound<'py, PyModule>) -> PyResult<Bound<'py, Masker>> {
    if let Some(state) = m.getattr_opt("_masker")? {
        return Ok(state.cast_into()?);
    }
    let py = m.py();
    let conf = py.import("airflow.sdk.configuration")?.getattr("conf")?;
    let hide = conf
        .call_method1("getboolean", ("core", "hide_sensitive_var_conn_fields"))?
        .extract()?;
    let extra: String = conf
        .call_method1("get", ("core", "sensitive_var_conn_names"))?
        .extract()?;
    let minimum = conf
        .call_method1("getint", ("logging", "min_length_masked_secret"))?
        .extract()?;
    let adapter = conf
        .call_method1("getimport", ("logging", "secret_mask_adapter"))?
        .extract()?;
    let state = Bound::new(
        py,
        Masker {
            policy: Policy::new(hide, &extra, minimum),
            enum_type: py.import("enum")?.getattr("Enum")?.unbind(),
            adapter,
            masks: Mutex::default(),
        },
    )?;
    // Import may release the GIL while another caller registers secrets.
    Ok(m.dict()
        .set_default_with_result("_masker", state)?
        .1
        .cast_into()?)
}

#[pyfunction(pass_module, signature=(secret,name=None))]
fn mask_secret(
    m: &Bound<'_, PyModule>,
    secret: &Bound<'_, PyAny>,
    name: Option<&str>,
) -> PyResult<()> {
    masker(m)?
        .get()
        .register(secret, name.unwrap_or_default(), 0)
}

impl Masker {
    fn add(&self, value: String) {
        if self.policy.accepts(&value) {
            self.masks.lock().unwrap().add(value);
        }
    }

    fn register(&self, value: &Bound<'_, PyAny>, name: &str, depth: usize) -> PyResult<()> {
        if depth > 128 {
            return Err(pyo3::exceptions::PyRecursionError::new_err("nested secret"));
        }
        if let Ok(dict) = value.cast::<PyDict>() {
            for (key, item) in dict.iter() {
                self.register(&item, key.extract().unwrap_or_default(), depth + 1)?;
            }
        } else if let Ok(text) = value.cast::<PyString>() {
            let s = text.to_str()?;
            if self.policy.accepts(s) && (name.is_empty() || self.policy.sensitive(name)) {
                self.add(s.to_owned());
                if let Some(adapter) = &self.adapter {
                    let adapted = adapter.bind(value.py()).call1((text,))?;
                    if adapted.is_instance_of::<PyString>() {
                        self.add(adapted.extract()?);
                    } else {
                        for item in adapted.try_iter()? {
                            self.add(item?.extract()?);
                        }
                    }
                }
            }
        } else if let Ok(items) = value.try_iter() {
            for item in items {
                self.register(&item?, name, depth + 1)?;
            }
        }
        Ok(())
    }
}

#[pyfunction(pass_module, signature=(value,name=None,max_depth=None,replacement="***"))]
fn redact<'py>(
    m: &Bound<'py, PyModule>,
    value: &Bound<'py, PyAny>,
    name: Option<&str>,
    max_depth: Option<i64>,
    replacement: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let state = masker(m)?;
    let masker = state.get();
    Redaction {
        masker,
        replacement,
        active: HashSet::new(),
        completed: HashMap::new(),
        limit: max_depth.filter(|d| *d != 0).unwrap_or(5),
    }
    .walk(value, masker.policy.sensitive(name.unwrap_or_default()), 0)
}

type Subtree<'py> = (Bound<'py, PyAny>, Bound<'py, PyAny>);

struct Redaction<'a, 'py> {
    active: HashSet<usize>,
    completed: HashMap<(usize, bool, i64), Subtree<'py>>,
    masker: &'a Masker,
    replacement: &'a str,
    limit: i64,
}

impl<'py> Redaction<'_, 'py> {
    fn walk(
        &mut self,
        value: &Bound<'py, PyAny>,
        hidden: bool,
        depth: i64,
    ) -> PyResult<Bound<'py, PyAny>> {
        // Ordinary containers must still be inspected beyond max_depth. Break
        // cycles and reuse shared subtrees only in the same redaction context.
        if !(value.is_instance_of::<PyDict>()
            || value.is_instance_of::<PyList>()
            || value.is_instance_of::<PyTuple>()
            || value.is_instance_of::<PySet>())
        {
            return self.convert(value, hidden, depth);
        }
        let id = value.as_ptr() as usize;
        let key = (id, hidden, depth);
        if let Some((_, result)) = self.completed.get(&key) {
            return Ok(result.clone());
        }
        if !self.active.insert(id) {
            return Ok(PyString::new(value.py(), "<redaction-failed>").into_any());
        }
        let result = self.convert(value, hidden, depth)?;
        self.active.remove(&id);
        // Keep the input alive so its identity cannot be recycled by Python.
        self.completed.insert(key, (value.clone(), result.clone()));
        Ok(result)
    }

    fn convert(
        &mut self,
        value: &Bound<'py, PyAny>,
        hidden: bool,
        depth: i64,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = value.py();
        if depth > 128 {
            return Ok(PyString::new(py, "<redaction-failed>").into_any());
        }
        if hidden && (depth > self.limit || value.is_instance_of::<PyString>()) {
            return Ok(PyString::new(py, self.replacement).into_any());
        }
        if let Ok(dict) = value.cast::<PyDict>() {
            let out = PyDict::new(py);
            for (key, item) in dict.iter() {
                let hide = hidden
                    || self
                        .masker
                        .policy
                        .sensitive(key.extract().unwrap_or_default());
                out.set_item(key, self.walk(&item, hide, depth + 1)?)?;
            }
            return Ok(out.into_any());
        }
        if value.is_instance_of::<PyList>()
            || value.is_instance_of::<PyTuple>()
            || value.is_instance_of::<PySet>()
        {
            let items = value
                .try_iter()?
                .map(|item| self.walk(&item?, hidden, depth + 1))
                .collect::<PyResult<Vec<_>>>()?;
            return if value.is_instance_of::<PyList>() {
                Ok(PyList::new(py, items)?.into_any())
            } else {
                Ok(PyTuple::new(py, items)?.into_any())
            };
        }
        if !hidden && value.is_instance(self.masker.enum_type.bind(py))? {
            return self.walk(&value.getattr("value")?, false, depth + 1);
        }
        if let Ok(text) = value.cast::<PyString>() {
            let result = self
                .masker
                .masks
                .lock()
                .unwrap()
                .replace(text.to_str()?, self.replacement);
            return Ok(PyString::new(py, &result).into_any());
        }
        // A provider may already have loaded the optional Kubernetes client.
        // Never import it on behalf of the SDK.
        if !hidden {
            let modules = py.import("sys")?.getattr("modules")?;
            if let Some(client) = modules.cast::<PyDict>()?.get_item("kubernetes.client")? {
                if let Ok(class) = client.getattr("V1EnvVar") {
                    if value.is_instance(&class)? {
                        let data = value.call_method0("to_dict")?.cast_into::<PyDict>()?;
                        if data.get_item("name")?.is_some_and(|name| {
                            self.masker
                                .policy
                                .sensitive(name.extract().unwrap_or_default())
                        }) && data.contains("value")?
                        {
                            data.set_item("value", self.replacement)?;
                            return Ok(data.into_any());
                        }
                        return self.walk(&data, false, depth);
                    }
                }
            }
        }
        Ok(value.clone())
    }
}
