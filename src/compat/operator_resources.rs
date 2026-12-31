use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

type Obj<'p> = Bound<'p, PyAny>;
type Dict<'p> = Bound<'p, PyDict>;

pub(crate) fn install(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Resources>()
}

#[pyclass(frozen, get_all, module = "riir_airflow._lowlevel")]
struct Resource {
    name: &'static str,
    units_str: &'static str,
    qty: Py<PyAny>,
}

#[pymethods]
impl Resource {
    fn to_dict<'p>(&self, py: Python<'p>) -> PyResult<Dict<'p>> {
        let result = PyDict::new(py);
        result.set_item("name", self.name)?;
        result.set_item("units_str", self.units_str)?;
        result.set_item("qty", &self.qty)?;
        Ok(result)
    }

    fn __eq__(&self, py: Python<'_>, other: &Self) -> PyResult<bool> {
        self.to_dict(py)?.eq(other.to_dict(py)?)
    }
}

#[pyclass(frozen, get_all, module = "riir_airflow._lowlevel")]
pub(crate) struct Resources {
    cpus: Py<Resource>,
    ram: Py<Resource>,
    disk: Py<Resource>,
    gpus: Py<Resource>,
}

#[pymethods]
impl Resources {
    #[new]
    #[pyo3(signature = (cpus=None, ram=None, disk=None, gpus=None))]
    fn new(
        py: Python<'_>,
        cpus: Option<Obj<'_>>,
        ram: Option<Obj<'_>>,
        disk: Option<Obj<'_>>,
        gpus: Option<Obj<'_>>,
    ) -> PyResult<Self> {
        let resource = |key: &str, name: &'static str, units_str, value: Option<Obj<'_>>| {
            let qty = match value {
                Some(qty) => qty,
                None => py
                    .import("airflow.sdk.configuration")?
                    .getattr("conf")?
                    .call_method1("getint", ("operators", format!("default_{key}")))?,
            };
            if qty.lt(0)? {
                return Err(PyValueError::new_err(format!(
                    "{name} quantity must be non-negative"
                )));
            }
            Py::new(
                py,
                Resource {
                    name,
                    units_str,
                    qty: qty.unbind(),
                },
            )
        };
        Ok(Self {
            cpus: resource("cpus", "CPU", "core(s)", cpus)?,
            ram: resource("ram", "RAM", "MB", ram)?,
            disk: resource("disk", "Disk", "MB", disk)?,
            gpus: resource("gpus", "GPU", "gpu(s)", gpus)?,
        })
    }

    fn to_dict<'p>(&self, py: Python<'p>) -> PyResult<Dict<'p>> {
        let result = PyDict::new(py);
        for (key, value) in [
            ("cpus", &self.cpus),
            ("ram", &self.ram),
            ("disk", &self.disk),
            ("gpus", &self.gpus),
        ] {
            result.set_item(key, value.get().to_dict(py)?)?;
        }
        Ok(result)
    }

    #[staticmethod]
    fn from_dict(resources_dict: Obj<'_>) -> PyResult<Self> {
        let qty = |key: &str| resources_dict.get_item(key)?.get_item("qty").map(Some);
        Self::new(
            resources_dict.py(),
            qty("cpus")?,
            qty("ram")?,
            qty("disk")?,
            qty("gpus")?,
        )
    }

    fn __eq__(&self, py: Python<'_>, other: &Self) -> PyResult<bool> {
        self.to_dict(py)?.eq(other.to_dict(py)?)
    }

    fn __reduce__<'p>(&self, py: Python<'p>) -> PyResult<(Obj<'p>, (Dict<'p>,))> {
        Ok((
            py.get_type::<Self>().getattr("from_dict")?,
            (self.to_dict(py)?,),
        ))
    }
}
