use pyo3::exceptions::{
    PyAttributeError, PyFileNotFoundError, PyKeyError, PyNotADirectoryError, PyTypeError,
    PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyBool, PyDict, PyModule, PyString, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.sdk.io.path";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

fn object_storage_path(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import(MODULE_PATH)?.getattr("ObjectStoragePath")
}

fn store_attach(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("airflow.sdk.io.store")?.getattr("attach")
}

fn none<'py>(py: Python<'py>) -> Bound<'py, PyAny> {
    py.None().into_bound(py)
}

fn protocol_or_file<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    if value.is_truthy()? {
        Ok(value.clone())
    } else {
        Ok(PyString::new(value.py(), "file").into_any())
    }
}

fn inject_authenticated_fs(
    instance: &Bound<'_, PyAny>,
    wrapped: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let py = instance.py();
    let conn_id = instance.getattr("_conn_id")?;
    if conn_id.is_none() {
        return Ok(());
    }
    let protocol = protocol_or_file(&wrapped.getattr("protocol")?)?;
    let attached = (|| -> PyResult<Bound<'_, PyAny>> {
        Ok(store_attach(py)?
            .call1((protocol, &conn_id))?
            .getattr("fs")?)
    })();
    match attached {
        Ok(fs) => wrapped.setattr("_fs_cached", fs),
        Err(_) => {
            let log = py
                .import("logging")?
                .call_method1("getLogger", (MODULE_PATH,))?;
            let message = format!(
                "Could not pre-populate authenticated filesystem for {} (conn_id={}); operations will attempt lazy resolution at first use.",
                wrapped.repr()?.to_string_lossy(),
                conn_id.repr()?.to_string_lossy(),
            );
            let kwargs = PyDict::new(py);
            kwargs.set_item("exc_info", true)?;
            log.call_method("debug", (message,), Some(&kwargs))?;
            Ok(())
        }
    }
}

#[pyfunction]
#[pyo3(signature = (instance, *args, **kwargs))]
fn _initialize(
    instance: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let py = instance.py();
    let kwargs = match kwargs {
        Some(value) => value.clone(),
        None => PyDict::new(py),
    };
    let protocol = kwargs.get_item("protocol")?.unwrap_or_else(|| none(py));
    let conn_id = kwargs.get_item("conn_id")?.unwrap_or_else(|| none(py));
    // Remaining kwargs are storage options.
    let storage_options = PyDict::new(py);
    for (key, value) in kwargs.iter() {
        let key_str = key.extract::<String>()?;
        if key_str == "protocol" || key_str == "conn_id" {
            continue;
        }
        storage_options.set_item(key, value)?;
    }
    if !storage_options.contains("conn_id")? {
        storage_options.set_item("conn_id", py.None())?;
    }

    let mut effective_protocol = protocol.clone();
    let mut positional: Vec<Bound<'_, PyAny>> = args.iter().collect();
    if !positional.is_empty() {
        let first = positional[0].clone();
        let instance_type = instance.get_type();
        if first.is_instance(&instance_type)? {
            storage_options.set_item("conn_id", first.getattr("conn_id")?)?;
        } else {
            let stringified = if first.is_instance_of::<PyString>() {
                first
            } else if first.hasattr("__fspath__")? {
                first.call_method0("__fspath__")?
            } else if first.hasattr("path")? {
                first.getattr("path")?
            } else {
                first
            };
            let mut parsed = py
                .import("urllib.parse")?
                .getattr("urlsplit")?
                .call1((stringified,))?;
            let netloc = parsed.getattr("netloc")?.extract::<String>()?;
            let (userinfo, have_info, hostinfo) = match netloc.rfind('@') {
                Some(index) => (
                    netloc[..index].to_string(),
                    true,
                    netloc[index + 1..].to_string(),
                ),
                None => (String::new(), false, netloc),
            };
            if have_info {
                let stored = if userinfo.is_empty() {
                    none(py)
                } else {
                    PyString::new(py, &userinfo).into_any()
                };
                storage_options.set_item("conn_id", stored)?;
                let kwargs = PyDict::new(py);
                kwargs.set_item("netloc", hostinfo)?;
                parsed = parsed.call_method("_replace", (), Some(&kwargs))?;
            }
            positional[0] = parsed.call_method0("geturl")?;
            if !effective_protocol.is_truthy()? {
                effective_protocol = parsed.getattr("scheme")?;
            }
        }
    }

    if !conn_id.is_none() {
        storage_options.set_item("conn_id", conn_id)?;
    }
    let stored_conn = storage_options
        .get_item("conn_id")?
        .unwrap_or_else(|| none(py));
    storage_options.del_item("conn_id")?;
    instance.setattr("_conn_id", stored_conn)?;

    let kwargs = PyDict::new(py);
    kwargs.set_item("protocol", &effective_protocol)?;
    for (key, value) in storage_options.iter() {
        kwargs.set_item(key, value)?;
    }
    let wrapped = py
        .import("upath")?
        .getattr("UPath")?
        .call(PyTuple::new(py, positional)?, Some(&kwargs))?;
    instance.setattr("__wrapped__", &wrapped)?;
    inject_authenticated_fs(instance, &wrapped)?;
    Ok(())
}

#[pyfunction]
fn _from_upath<'py>(
    cls_or_self: &Bound<'py, PyAny>,
    upath: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = cls_or_self.py();
    let is_class = cls_or_self.is_instance_of::<PyType>();
    let is_instance = !is_class;
    let cls = if is_class {
        cls_or_self.clone()
    } else {
        cls_or_self.get_type().into_any()
    };
    if upath.is_instance(&cls)? {
        return Ok(upath.clone());
    }
    let obj = py
        .import("builtins")?
        .getattr("object")?
        .getattr("__new__")?
        .call1((&cls,))?;
    obj.setattr("__wrapped__", upath)?;
    let conn_id = if is_instance {
        cls_or_self.getattr("_conn_id").unwrap_or_else(|_| none(py))
    } else {
        none(py)
    };
    obj.setattr("_conn_id", conn_id)?;
    if !upath.hasattr("_fs_cached")? {
        inject_authenticated_fs(&obj, upath)?;
    }
    Ok(obj.into_any())
}

#[pyfunction]
fn _inject_authenticated_fs(
    instance: &Bound<'_, PyAny>,
    wrapped: &Bound<'_, PyAny>,
) -> PyResult<()> {
    inject_authenticated_fs(instance, wrapped)
}

#[pyfunction]
fn _conn_id(instance: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    Ok(instance
        .getattr("_conn_id")
        .unwrap_or_else(|_| none(instance.py()))
        .unbind())
}

#[pyfunction]
fn _fs<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = instance.py();
    let protocol = protocol_or_file(&instance.getattr("protocol")?)?;
    store_attach(py)?
        .call1((protocol, instance.getattr("conn_id")?))?
        .getattr("fs")
}

fn split_url<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    instance.getattr("_url")
}

#[pyfunction]
fn _bucket(instance: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = instance.py();
    let url = split_url(instance)?;
    if url.is_truthy()? {
        Ok(url.getattr("netloc")?.unbind())
    } else {
        Ok(PyString::new(py, "").into_any().unbind())
    }
}

#[pyfunction]
fn _key(instance: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = instance.py();
    let url = split_url(instance)?;
    if url.is_truthy()? {
        Ok(url
            .getattr("path")?
            .call_method1("lstrip", (instance.getattr("sep")?,))?
            .unbind())
    } else {
        Ok(PyString::new(py, "").into_any().unbind())
    }
}

#[pyfunction]
fn _namespace(instance: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = instance.py();
    let bucket = _bucket(instance)?;
    let bucket = bucket.bind(py);
    if bucket.is_truthy()? {
        Ok(PyString::new(
            py,
            &format!(
                "{}://{}",
                instance.getattr("protocol")?.str()?,
                bucket.str()?
            ),
        )
        .into_any()
        .unbind())
    } else {
        Ok(instance.getattr("protocol")?.unbind())
    }
}

#[pyclass(name = "_TrackingFileCall", module = "airflow.sdk.io.path")]
struct TrackingFileCall {
    path: Py<PyAny>,
    obj: Py<PyAny>,
    name: String,
}

#[pymethods]
impl TrackingFileCall {
    #[pyo3(signature = (*args, **kwargs))]
    fn __call__(
        &self,
        py: Python<'_>,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Py<PyAny>> {
        let path = self.path.bind(py);
        let collector = lineage_collector(py)?;
        if self.name == "read" {
            record_asset(&collector, "add_input_asset", path, path.str()?.as_any())?;
        } else if self.name == "write" {
            record_asset(&collector, "add_output_asset", path, path.str()?.as_any())?;
        }
        Ok(self
            .obj
            .bind(py)
            .call_method(self.name.as_str(), args, kwargs)?
            .unbind())
    }
}

#[pyclass(name = "_TrackingFileWrapper", module = "airflow.sdk.io.path")]
struct TrackingFileWrapper {
    path: Py<PyAny>,
    obj: Py<PyAny>,
}

#[pymethods]
impl TrackingFileWrapper {
    #[new]
    fn new(path: Py<PyAny>, obj: Py<PyAny>) -> Self {
        Self { path, obj }
    }

    fn __getattr__<'py>(&self, py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
        let attr = self.obj.bind(py).getattr(name)?;
        if !attr.is_callable() {
            return Ok(attr);
        }
        Bound::new(
            py,
            TrackingFileCall {
                path: self.path.clone_ref(py),
                obj: self.obj.clone_ref(py),
                name: name.to_string(),
            },
        )
        .map(|value| value.into_any())
    }

    fn __iter__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.obj.bind(py).call_method0("__iter__")
    }

    fn __getitem__<'py>(
        &self,
        py: Python<'py>,
        key: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.obj.bind(py).call_method1("__getitem__", (key,))
    }

    fn __enter__<'py>(slf: PyRef<'py, Self>) -> PyResult<PyRef<'py, Self>> {
        slf.obj.bind(slf.py()).call_method0("__enter__")?;
        Ok(slf)
    }

    #[pyo3(signature = (exc_type=None, exc_val=None, exc_tb=None))]
    fn __exit__(
        &self,
        py: Python<'_>,
        exc_type: Option<&Bound<'_, PyAny>>,
        exc_val: Option<&Bound<'_, PyAny>>,
        exc_tb: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        Ok(self
            .obj
            .bind(py)
            .call_method1("__exit__", (exc_type, exc_val, exc_tb))?
            .unbind())
    }
}

#[pyfunction]
#[pyo3(signature = (instance, mode="r", **kwargs))]
fn _open<'py>(
    instance: &Bound<'py, PyAny>,
    mode: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = instance.py();
    let kwargs = match kwargs {
        Some(value) => value.clone(),
        None => PyDict::new(py),
    };
    let buffering = match kwargs.get_item("buffering")? {
        Some(value) => {
            kwargs.del_item("buffering")?;
            value
        }
        None => none(py),
    };
    if !kwargs.contains("block_size")? {
        kwargs.set_item("block_size", buffering)?;
    }

    let open_kwargs = PyDict::new(py);
    open_kwargs.set_item("mode", mode)?;
    for (key, value) in kwargs.iter() {
        open_kwargs.set_item(key, value)?;
    }
    let file = instance.getattr("fs")?.call_method(
        "open",
        (instance.getattr("path")?,),
        Some(&open_kwargs),
    )?;
    let wrapper = Bound::new(
        py,
        TrackingFileWrapper::new(instance.clone().unbind(), file.unbind()),
    )?;
    Ok(wrapper.into_any())
}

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

#[pyfunction]
fn _stat<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = instance.py();
    let stat_result = py.import(MODULE_PATH)?.getattr("stat_result")?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("protocol", instance.getattr("protocol")?)?;
    kwargs.set_item("conn_id", instance.getattr("conn_id")?)?;
    stat_result.call(
        (instance
            .getattr("fs")?
            .call_method1("stat", (instance.getattr("path")?,))?,),
        Some(&kwargs),
    )
}

fn dict_item<'py>(dictionary: &Bound<'py, PyDict>, key: &str) -> PyResult<Bound<'py, PyAny>> {
    dictionary
        .get_item(key)?
        .ok_or_else(|| PyKeyError::new_err(key.to_string()))
}

#[pyfunction]
fn _samefile(instance: &Bound<'_, PyAny>, other_path: &Bound<'_, PyAny>) -> PyResult<bool> {
    if !other_path.is_instance(&object_storage_path(instance.py())?)? {
        return Ok(false);
    }
    let stat = _stat(instance)?.cast_into::<PyDict>()?;
    let other_stat = _stat(other_path)?.cast_into::<PyDict>()?;
    Ok(
        dict_item(&stat, "protocol")?.eq(&dict_item(&other_stat, "protocol")?)?
            && dict_item(&stat, "conn_id")?.eq(&dict_item(&other_stat, "conn_id")?)?
            && dict_item(&stat, "ino")?.eq(&dict_item(&other_stat, "ino")?)?,
    )
}

#[pyfunction]
fn _replace<'py>(
    instance: &Bound<'py, PyAny>,
    target: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    instance.call_method1("rename", (target,))
}

#[pyfunction]
fn _cwd<'py>(cls: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let upath = cls
        .py()
        .import("upath")?
        .getattr("UPath")?
        .call_method0("cwd")?;
    _from_upath(cls, &upath)
}

#[pyfunction]
fn _home<'py>(cls: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let upath = cls
        .py()
        .import("upath")?
        .getattr("UPath")?
        .call_method0("home")?;
    _from_upath(cls, &upath)
}

#[pyfunction]
fn _ukey(instance: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    Ok(instance
        .getattr("fs")?
        .call_method1("ukey", (instance.getattr("path")?,))?
        .unbind())
}

#[pyfunction]
fn _checksum(instance: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    Ok(instance
        .getattr("fs")?
        .call_method1("checksum", (instance.getattr("path")?,))?
        .unbind())
}

#[pyfunction]
#[pyo3(signature = (instance, offset, length, delimiter=None))]
fn _read_block<'py>(
    instance: &Bound<'py, PyAny>,
    offset: &Bound<'py, PyAny>,
    length: &Bound<'py, PyAny>,
    delimiter: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = instance.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("offset", offset)?;
    kwargs.set_item("length", length)?;
    kwargs.set_item("delimiter", delimiter.cloned().unwrap_or_else(|| none(py)))?;
    instance
        .getattr("fs")?
        .call_method("read_block", (instance.getattr("path")?,), Some(&kwargs))
}

#[pyfunction]
#[pyo3(signature = (instance, expiration=100, **kwargs))]
fn _sign<'py>(
    instance: &Bound<'py, PyAny>,
    expiration: i64,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = instance.py();
    let call_kwargs = PyDict::new(py);
    call_kwargs.set_item("expiration", expiration)?;
    if let Some(kwargs) = kwargs {
        for (key, value) in kwargs.iter() {
            call_kwargs.set_item(key, value)?;
        }
    }
    instance
        .getattr("fs")?
        .call_method("sign", (instance.getattr("path")?,), Some(&call_kwargs))
}

#[pyfunction]
fn _size(instance: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    Ok(instance
        .getattr("fs")?
        .call_method1("size", (instance.getattr("path")?,))?
        .unbind())
}

fn copy_kwargs<'py>(
    kwargs: &Bound<'py, PyDict>,
    recursive: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    let result = PyDict::new(kwargs.py());
    result.set_item("recursive", recursive)?;
    for (key, value) in kwargs.iter() {
        result.set_item(key, value)?;
    }
    Ok(result)
}

#[pyfunction]
#[pyo3(signature = (instance, dst, **kwargs))]
fn _cp_file(
    instance: &Bound<'_, PyAny>,
    dst: &Bound<'_, PyAny>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let py = instance.py();
    let kwargs = match kwargs {
        Some(value) => value.clone(),
        None => PyDict::new(py),
    };
    let mut dst = dst.clone();
    let dst_key = dst.getattr("key")?;
    let sep = instance.getattr("sep")?;
    if dst_key.call_method1("endswith", (&sep,))?.is_truthy()? || !dst_key.is_truthy()? {
        let mkdir_kwargs = PyDict::new(py);
        mkdir_kwargs.set_item("exist_ok", true)?;
        mkdir_kwargs.set_item("parents", true)?;
        dst.call_method("mkdir", (), Some(&mkdir_kwargs))?;
        dst = dst.call_method1("__truediv__", (instance.getattr("key")?,))?;
    } else if dst.call_method0("is_dir")?.is_truthy()? {
        dst = dst.call_method1("__truediv__", (instance.getattr("key")?,))?;
    }

    let stack = py.import("contextlib")?.getattr("ExitStack")?.call0()?;
    let reader = stack.call_method1("enter_context", (instance.call_method1("open", ("rb",))?,));
    let reader = match reader {
        Ok(reader) => reader,
        Err(error) => {
            let _ = stack.call_method0("close");
            return Err(error);
        }
    };
    let writer = stack.call_method1("enter_context", (dst.call_method1("open", ("wb",))?,));
    let writer = match writer {
        Ok(writer) => writer,
        Err(error) => {
            let _ = stack.call_method0("close");
            return Err(error);
        }
    };
    let result = py
        .import("shutil")?
        .getattr("copyfileobj")?
        .call((reader, writer), Some(&kwargs));
    let closed = stack.call_method0("close");
    result?;
    closed?;
    Ok(())
}

fn lineage_collector(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("airflow.sdk.lineage")?
        .getattr("get_hook_lineage_collector")?
        .call0()
}

fn record_asset(
    collector: &Bound<'_, PyAny>,
    method: &str,
    context: &Bound<'_, PyAny>,
    uri: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let kwargs = PyDict::new(collector.py());
    kwargs.set_item("context", context)?;
    kwargs.set_item("uri", uri)?;
    collector.call_method(method, (), Some(&kwargs))?;
    Ok(())
}

fn to_object_storage_path<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    if value.is_instance_of::<PyString>() {
        object_storage_path(value.py())?.call1((value,))
    } else {
        Ok(value.clone())
    }
}

#[pyfunction]
#[pyo3(signature = (instance, dst, recursive=false, **kwargs))]
fn _copy(
    instance: &Bound<'_, PyAny>,
    dst: &Bound<'_, PyAny>,
    recursive: bool,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let py = instance.py();
    let kwargs = match kwargs {
        Some(value) => value.clone(),
        None => PyDict::new(py),
    };
    let recursive = PyBool::new(py, recursive).to_owned().into_any();
    let dst = to_object_storage_path(dst)?;
    let samestore = instance.call_method1("samestore", (&dst,))?.is_truthy()?;
    let protocol = instance.getattr("protocol")?;
    let dst_protocol = dst.getattr("protocol")?;
    if samestore
        || protocol.eq(PyString::new(py, "file"))?
        || dst_protocol.eq(PyString::new(py, "file"))?
    {
        let collector = lineage_collector(py)?;
        record_asset(
            &collector,
            "add_input_asset",
            instance,
            instance.str()?.as_any(),
        )?;
        let dst_uri = dst.str()?;
        record_asset(&collector, "add_output_asset", &dst, dst_uri.as_any())?;
    }

    let fs = instance.getattr("fs")?;
    let path = instance.getattr("path")?;
    let dst_path = dst.getattr("path")?;
    let call_kwargs = copy_kwargs(&kwargs, &recursive)?;
    if samestore {
        fs.call_method("copy", (path, dst_path), Some(&call_kwargs))?;
        return Ok(py.None());
    }

    if protocol.eq(PyString::new(py, "file"))? {
        dst.getattr("fs")?
            .call_method("put", (path, dst_path), Some(&call_kwargs))?;
        return Ok(py.None());
    }

    if dst_protocol.eq(PyString::new(py, "file"))? {
        fs.call_method("get", (path, dst_path), Some(&call_kwargs))?;
        return Ok(py.None());
    }

    if !instance.call_method0("exists")?.is_truthy()? {
        return Err(PyFileNotFoundError::new_err(format!(
            "{} does not exist",
            instance.str()?
        )));
    }

    if instance.call_method0("is_dir")?.is_truthy()? {
        if dst.call_method0("is_file")?.is_truthy()? {
            return Err(PyValueError::new_err("Cannot copy directory to a file."));
        }
        let mkdir_kwargs = PyDict::new(py);
        mkdir_kwargs.set_item("exist_ok", true)?;
        mkdir_kwargs.set_item("parents", true)?;
        dst.call_method("mkdir", (), Some(&mkdir_kwargs))?;

        let expand_kwargs = PyDict::new(py);
        expand_kwargs.set_item("recursive", true)?;
        for (key, value) in kwargs.iter() {
            expand_kwargs.set_item(key, value)?;
        }
        let expanded = fs.call_method("expand_path", (path,), Some(&expand_kwargs))?;
        for entry in expanded.try_iter()? {
            let entry = entry?;
            if entry.eq(&instance.getattr("path")?)? {
                continue;
            }
            let child_kwargs = PyDict::new(py);
            child_kwargs.set_item("protocol", instance.getattr("protocol")?)?;
            child_kwargs.set_item("conn_id", instance.getattr("conn_id")?)?;
            let child = object_storage_path(py)?.call((&entry,), Some(&child_kwargs))?;
            if child.call_method0("is_dir")?.is_truthy()? {
                continue;
            }
            _cp_file(&child, &dst, Some(&PyDict::new(py)))?;
        }
        return Ok(py.None());
    }

    _cp_file(instance, &dst, Some(&kwargs))?;
    Ok(py.None())
}

fn ensure_directory<'py>(target_dir: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let target_dir = to_object_storage_path(target_dir)?;
    if !target_dir.call_method0("is_dir")?.is_truthy()? {
        return Err(PyNotADirectoryError::new_err(format!(
            "Destination {} is not a directory.",
            target_dir.str()?
        )));
    }
    Ok(target_dir)
}

#[pyfunction]
#[pyo3(signature = (instance, target_dir, recursive=false, **kwargs))]
fn _copy_into(
    instance: &Bound<'_, PyAny>,
    target_dir: &Bound<'_, PyAny>,
    recursive: bool,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let py = instance.py();
    let kwargs = match kwargs {
        Some(value) => value.clone(),
        None => PyDict::new(py),
    };
    let recursive = PyBool::new(py, recursive).to_owned().into_any();
    let target_dir = ensure_directory(target_dir)?;
    let dst_path = target_dir.call_method1("__truediv__", (instance.getattr("name")?,))?;
    let call_kwargs = copy_kwargs(&kwargs, &recursive)?;
    instance.call_method("copy", (dst_path,), Some(&call_kwargs))?;
    Ok(py.None())
}

#[pyfunction]
#[pyo3(signature = (instance, path, recursive=false, **kwargs))]
fn _move(
    instance: &Bound<'_, PyAny>,
    path: &Bound<'_, PyAny>,
    recursive: bool,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let py = instance.py();
    let kwargs = match kwargs {
        Some(value) => value.clone(),
        None => PyDict::new(py),
    };
    let recursive = PyBool::new(py, recursive).to_owned().into_any();
    let path = to_object_storage_path(path)?;
    if instance.call_method1("samestore", (&path,))?.is_truthy()? {
        let collector = lineage_collector(py)?;
        record_asset(
            &collector,
            "add_input_asset",
            instance,
            instance.str()?.as_any(),
        )?;
        let path_uri = path.str()?;
        record_asset(&collector, "add_output_asset", &path, path_uri.as_any())?;
        let call_kwargs = copy_kwargs(&kwargs, &recursive)?;
        return Ok(instance
            .getattr("fs")?
            .call_method(
                "move",
                (instance.getattr("path")?, path.getattr("path")?),
                Some(&call_kwargs),
            )?
            .unbind());
    }

    let call_kwargs = copy_kwargs(&kwargs, &recursive)?;
    instance.call_method("copy", (&path,), Some(&call_kwargs))?;
    instance.call_method0("unlink")?;
    Ok(py.None())
}

#[pyfunction]
#[pyo3(signature = (instance, target_dir, recursive=false, **kwargs))]
fn _move_into(
    instance: &Bound<'_, PyAny>,
    target_dir: &Bound<'_, PyAny>,
    recursive: bool,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let py = instance.py();
    let kwargs = match kwargs {
        Some(value) => value.clone(),
        None => PyDict::new(py),
    };
    let recursive = PyBool::new(py, recursive).to_owned().into_any();
    let target_dir = ensure_directory(target_dir)?;
    let dst_path = target_dir.call_method1("__truediv__", (instance.getattr("name")?,))?;
    let call_kwargs = copy_kwargs(&kwargs, &recursive)?;
    instance.call_method("move", (dst_path,), Some(&call_kwargs))?;
    Ok(py.None())
}

#[pyfunction]
fn _serialize(instance: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = instance.py();
    let result = PyDict::new(py);
    result.set_item("path", instance.str()?)?;
    result.set_item("conn_id", instance.getattr("conn_id")?)?;
    result.set_item(
        "kwargs",
        py.import("builtins")?
            .getattr("dict")?
            .call1((instance.getattr("storage_options")?,))?,
    )?;
    Ok(result.into_any().unbind())
}

#[pyfunction]
fn _deserialize<'py>(
    cls: &Bound<'py, PyAny>,
    data: &Bound<'py, PyAny>,
    version: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = cls.py();
    let version = version.extract::<i64>()?;
    let current = cls.getattr("__version__")?.extract::<i64>()?;
    if version > current {
        return Err(PyValueError::new_err(format!(
            "Cannot deserialize version {version} with version {current}."
        )));
    }

    let kwargs = py
        .import("builtins")?
        .getattr("dict")?
        .call1((data.call_method1("pop", ("kwargs",))?,))?
        .cast_into::<PyDict>()?;
    let path = data.call_method1("pop", ("path",))?;
    let conn_id = data.call_method1("pop", ("conn_id", none(py)))?;
    kwargs.set_item("conn_id", conn_id)?;
    object_storage_path(py)?.call((path,), Some(&kwargs))
}

#[pyfunction]
fn _samestore(instance: &Bound<'_, PyAny>, other: &Bound<'_, PyAny>) -> PyResult<bool> {
    if !other.is_instance(&object_storage_path(instance.py())?)? {
        return Ok(false);
    }
    Ok(instance
        .getattr("protocol")?
        .eq(&other.getattr("protocol")?)?
        && instance
            .getattr("conn_id")?
            .eq(&other.getattr("conn_id")?)?)
}

#[pyfunction]
fn _hash(instance: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = instance.py();
    match instance.getattr("_hash_cached") {
        Ok(value) => Ok(value.unbind()),
        Err(error) if error.is_instance_of::<PyAttributeError>(py) => {
            let value = py
                .import("builtins")?
                .getattr("hash")?
                .call1((instance.str()?,))?;
            instance.setattr("_hash_cached", &value)?;
            Ok(value.unbind())
        }
        Err(error) => Err(error),
    }
}

#[pyfunction]
fn _eq(instance: &Bound<'_, PyAny>, other: &Bound<'_, PyAny>) -> PyResult<bool> {
    if !instance.call_method1("samestore", (other,))?.is_truthy()? {
        return Ok(false);
    }
    Ok(instance.str()?.to_string_lossy() == other.str()?.to_string_lossy())
}

#[pyfunction]
fn _str(instance: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = instance.py();
    let protocol = instance.getattr("protocol")?;
    let conn_id = instance.getattr("conn_id")?;
    if protocol.is_truthy()? && conn_id.is_truthy()? {
        Ok(PyString::new(
            py,
            &format!(
                "{}://{}@{}",
                protocol.str()?,
                conn_id.str()?,
                instance.getattr("path")?.str()?
            ),
        )
        .into_any()
        .unbind())
    } else {
        Ok(instance.getattr("__wrapped__")?.str()?.into_any().unbind())
    }
}

#[pyclass(name = "_ClassOrInstanceMethod", module = "airflow.sdk.io.path")]
struct ClassOrInstanceMethod {
    func: Py<PyAny>,
}

#[pymethods]
impl ClassOrInstanceMethod {
    #[new]
    fn new(func: Py<PyAny>) -> Self {
        Self { func }
    }

    fn __get__<'py>(
        &self,
        py: Python<'py>,
        instance: Option<&Bound<'py, PyAny>>,
        owner: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let Some(target) = instance.or(owner) else {
            return Err(PyTypeError::new_err(
                "class-or-instance method requires an owner",
            ));
        };
        py.import("functools")?
            .getattr("partial")?
            .call1((self.func.bind(py), target))
    }
}

fn partial_method<'py>(
    py: Python<'py>,
    func: Bound<'py, pyo3::types::PyCFunction>,
) -> PyResult<Bound<'py, PyAny>> {
    py.import("functools")?
        .getattr("partialmethod")?
        .call1((func,))
}

fn class_or_instance_method<'py>(
    py: Python<'py>,
    func: Bound<'py, pyo3::types::PyCFunction>,
) -> PyResult<Bound<'py, PyAny>> {
    Bound::new(
        py,
        ClassOrInstanceMethod {
            func: func.into_any().unbind(),
        },
    )
    .map(|value| value.into_any())
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.add_class::<TrackingFileWrapper>()?;
    module.add("attach", store_attach(py)?)?;

    let builtins = py.import("builtins")?;
    let property = builtins.getattr("property")?;
    let fields = PyDict::new(py);
    fields.set_item("__module__", MODULE_PATH)?;
    for key in ["dev", "size", "gid", "uid", "ino", "nlink", "mtime", "mode"] {
        fields.set_item(format!("st_{key}"), property.call1((StatField(key),))?)?;
    }
    module.add(
        "stat_result",
        py.get_type::<PyType>()
            .call1(("stat_result", (py.get_type::<PyDict>(),), fields))?,
    )?;
    let classmethod = builtins.getattr("classmethod")?;

    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__doc__", "A path-like object for object storage.")?;
    namespace.set_item("__version__", 1i32)?;
    namespace.set_item("sep", "/")?;
    namespace.set_item("root_marker", "/")?;
    namespace.set_item(
        "__slots__",
        PyTuple::new(
            py,
            [
                PyString::new(py, "_conn_id"),
                PyString::new(py, "_hash_cached"),
            ],
        )?,
    )?;

    namespace.set_item(
        "__init__",
        partial_method(py, wrap_pyfunction!(_initialize, module)?)?,
    )?;
    namespace.set_item(
        "_from_upath",
        class_or_instance_method(py, wrap_pyfunction!(_from_upath, module)?)?,
    )?;
    namespace.set_item(
        "_inject_authenticated_fs",
        partial_method(py, wrap_pyfunction!(_inject_authenticated_fs, module)?)?,
    )?;

    for (name, getter) in [
        ("conn_id", wrap_pyfunction!(_conn_id, module)?),
        ("fs", wrap_pyfunction!(_fs, module)?),
        ("container", wrap_pyfunction!(_bucket, module)?),
        ("bucket", wrap_pyfunction!(_bucket, module)?),
        ("key", wrap_pyfunction!(_key, module)?),
        ("namespace", wrap_pyfunction!(_namespace, module)?),
    ] {
        namespace.set_item(name, property.call1((getter,))?)?;
    }

    for (name, function) in [
        ("open", wrap_pyfunction!(_open, module)?),
        ("stat", wrap_pyfunction!(_stat, module)?),
        ("samefile", wrap_pyfunction!(_samefile, module)?),
        ("replace", wrap_pyfunction!(_replace, module)?),
        ("ukey", wrap_pyfunction!(_ukey, module)?),
        ("checksum", wrap_pyfunction!(_checksum, module)?),
        ("read_block", wrap_pyfunction!(_read_block, module)?),
        ("sign", wrap_pyfunction!(_sign, module)?),
        ("size", wrap_pyfunction!(_size, module)?),
        ("_cp_file", wrap_pyfunction!(_cp_file, module)?),
        ("copy", wrap_pyfunction!(_copy, module)?),
        ("copy_into", wrap_pyfunction!(_copy_into, module)?),
        ("move", wrap_pyfunction!(_move, module)?),
        ("move_into", wrap_pyfunction!(_move_into, module)?),
        ("serialize", wrap_pyfunction!(_serialize, module)?),
        ("samestore", wrap_pyfunction!(_samestore, module)?),
        ("__hash__", wrap_pyfunction!(_hash, module)?),
        ("__eq__", wrap_pyfunction!(_eq, module)?),
        ("__str__", wrap_pyfunction!(_str, module)?),
    ] {
        namespace.set_item(name, partial_method(py, function)?)?;
    }

    for (name, function) in [
        ("cwd", wrap_pyfunction!(_cwd, module)?),
        ("home", wrap_pyfunction!(_home, module)?),
        ("deserialize", wrap_pyfunction!(_deserialize, module)?),
    ] {
        namespace.set_item(name, classmethod.call1((function,))?)?;
    }

    let proxy_upath = py.import("upath.extensions")?.getattr("ProxyUPath")?;
    let bases = PyTuple::new(py, [&proxy_upath])?;
    let cls = builtins
        .getattr("type")?
        .call1(("ObjectStoragePath", bases, namespace))?;

    module.add("ObjectStoragePath", cls)?;
    Ok(())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || {
            let module = PyModule::new(py, MODULE_PATH)?;
            module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
            Ok::<_, PyErr>(module.unbind())
        })?
        .bind(py)
        .clone())
}
