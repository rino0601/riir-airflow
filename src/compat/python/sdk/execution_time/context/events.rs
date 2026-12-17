use super::*;
use pyo3::PyTypeInfo;
use pyo3::exceptions::PyValueError;
use pyo3::types::{PyInt, PyType};

const ASSET: &str = crate::compat::python::sdk::definitions::asset::MODULE_PATH;

fn asset_type<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    object(py, ASSET, name)
}

pub(super) fn is_asset(value: &Bound<'_, PyAny>, name: &str) -> PyResult<bool> {
    value.is_instance(&asset_type(value.py(), name)?)
}

fn asset_key<'py>(asset: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    asset_type(asset.py(), "AssetUniqueKey")?.call_method1("from_asset", (asset,))
}

fn alias_key<'py>(alias: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    asset_type(alias.py(), "AssetAliasUniqueKey")?.call_method1("from_asset_alias", (alias,))
}

fn asset_from_ref<'py>(reference: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = reference.py();
    let (field, request_type) = if is_asset(reference, "AssetNameRef")? {
        ("name", "GetAssetByName")
    } else if is_asset(reference, "AssetUriRef")? {
        ("uri", "GetAssetByUri")
    } else {
        return Err(PyTypeError::new_err(format!(
            "Unimplemented asset ref: {}",
            reference.get_type()
        )));
    };
    let response = checked(request(
        request_type,
        &fields(py, [(field, reference.getattr(field)?)])?,
    )?)?;
    asset_type(py, "Asset")?.call((), Some(&dump(&response)?))
}

fn resolve<'py>(reference: &Bound<'py, PyAny>) -> PyResult<(Bound<'py, PyAny>, Bound<'py, PyAny>)> {
    let py = reference.py();
    let cache = object(py, MODULE_PATH, "_asset_ref_cache")?.cast_into::<PyDict>()?;
    if let Some(entry) = cache.get_item(reference)? {
        return entry.extract();
    }
    let asset = asset_from_ref(reference)?;
    let key = asset_key(&asset)?;
    let extra = asset.getattr("extra")?;
    for (class, field) in [("AssetNameRef", "name"), ("AssetUriRef", "uri")] {
        let reference = asset_type(py, class)?
            .call((), Some(&fields(py, [(field, asset.getattr(field)?)])?))?;
        cache.set_item(reference, (&key, &extra))?;
    }
    Ok((key, extra))
}

fn lookup_key<'py>(key: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    if is_asset(key, "Asset")? {
        asset_key(key)
    } else if is_asset(key, "AssetAlias")? {
        alias_key(key)
    } else if is_asset(key, "AssetRef")? {
        resolve(key).map(|(key, _)| key)
    } else {
        Err(PyTypeError::new_err(format!(
            "Key should be either an asset or an asset alias, not {}",
            key.get_type()
        )))
    }
}

fn by_asset<'py>(
    slf: &Bound<'py, PyAny>,
    name: Option<Bound<'py, PyAny>>,
    uri: Option<Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let kwargs = PyDict::new(py);
    for (field, value) in [("name", name), ("uri", uri)] {
        if let Some(value) = value
            && value.is_truthy()?
        {
            kwargs.set_item(field, value)?;
        }
    }
    let asset = asset_type(py, "Asset")?;
    let key = match kwargs.len() {
        2 => asset.call((), Some(&kwargs))?,
        1 => asset.call_method("ref", (), Some(&kwargs))?,
        _ => return Err(PyValueError::new_err("name and uri cannot both be None")),
    };
    slf.get_item(key)
}

fn by_alias<'py>(slf: &Bound<'py, PyAny>, name: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    slf.get_item(asset_type(py, "AssetAlias")?.call((), Some(&fields(py, [("name", name)])?))?)
}

fn iter_assets<'py>(keys: &Bound<'py, PyDict>) -> PyResult<Bound<'py, PyAny>> {
    // Map lazily so converting a key follows the same timing as the upstream iterator.
    let convert = pyo3::types::PyCFunction::new_closure(keys.py(), None, None, |args, _| {
        let key = args.get_item(0)?;
        let method = if is_asset(&key, "AssetUniqueKey")? {
            "to_asset"
        } else {
            "to_asset_alias"
        };
        key.call_method0(method).map(Bound::unbind)
    })?;
    object(keys.py(), "builtins", "map")?.call1((convert, keys.try_iter()?))
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass)]
struct OutletEventAccessor {
    #[pyo3(get, set)]
    key: Py<PyAny>,
    #[pyo3(get, set)]
    extra: Py<PyAny>,
    #[pyo3(get, set)]
    asset_alias_events: Py<PyAny>,
    #[pyo3(get, set)]
    partition_keys: Py<PyAny>,
    #[pyo3(get, set, name = "_PARTITION_KEY_MAX_LENGTH")]
    _partition_key_max_length: usize,
}

#[pymethods]
impl OutletEventAccessor {
    #[new]
    #[allow(non_snake_case)]
    #[pyo3(signature = (key, extra=None, asset_alias_events=None, partition_keys=None, _PARTITION_KEY_MAX_LENGTH=250))]
    fn new(
        py: Python<'_>,
        key: Py<PyAny>,
        extra: Option<Py<PyAny>>,
        asset_alias_events: Option<Py<PyAny>>,
        partition_keys: Option<Py<PyAny>>,
        _PARTITION_KEY_MAX_LENGTH: usize,
    ) -> PyResult<Self> {
        Ok(Self {
            key,
            extra: extra.unwrap_or_else(|| PyDict::new(py).into_any().unbind()),
            asset_alias_events: asset_alias_events
                .unwrap_or_else(|| PyList::empty(py).into_any().unbind()),
            partition_keys: match partition_keys {
                Some(keys) => keys,
                None => PySet::empty(py)?.into_any().unbind(),
            },
            _partition_key_max_length: _PARTITION_KEY_MAX_LENGTH,
        })
    }

    fn add_partitions(&self, keys: Bound<'_, PyAny>) -> PyResult<()> {
        let py = keys.py();
        if is_asset(self.key.bind(py), "AssetAliasUniqueKey")? {
            return Err(PyTypeError::new_err(
                "add_partitions() is not supported on asset alias outlet events; partition keys can only be attached to a concrete asset.",
            ));
        }
        let keys = if keys.is_instance_of::<PyString>() {
            PyList::new(py, [keys])?
        } else {
            PyList::new(py, keys.try_iter()?.collect::<PyResult<Vec<_>>>()?)?
        };
        for key in &keys {
            if !key.call_method0("strip")?.is_truthy()? {
                return Err(PyValueError::new_err(format!(
                    "partition_key must not be empty or whitespace-only; got {}.",
                    key.repr()?
                )));
            }
            let len = key.len()?;
            if len > self._partition_key_max_length {
                return Err(PyValueError::new_err(format!(
                    "partition_key must be at most {} characters; got {len}.",
                    self._partition_key_max_length
                )));
            }
        }
        self.partition_keys
            .bind(py)
            .call_method1("update", (keys,))?;
        Ok(())
    }

    #[pyo3(signature = (asset, extra=None))]
    fn add(&self, asset: Bound<'_, PyAny>, extra: Option<Bound<'_, PyAny>>) -> PyResult<()> {
        let py = asset.py();
        let key = self.key.bind(py);
        if !is_asset(key, "AssetAliasUniqueKey")? {
            return Ok(());
        }
        let (asset_key, asset_extra) = if is_asset(&asset, "AssetRef")? {
            resolve(&asset)?
        } else {
            (asset_key(&asset)?, asset.getattr("extra")?)
        };
        let extra = match extra {
            Some(extra) if extra.is_truthy()? => extra,
            _ => PyDict::new(py).into_any(),
        };
        let kwargs = fields(
            py,
            [
                ("source_alias_name", key.getattr("name")?),
                ("dest_asset_key", asset_key),
                ("dest_asset_extra", asset_extra),
                ("extra", extra),
            ],
        )?;
        let event = asset_type(py, "AssetAliasEvent")?.call((), Some(&kwargs))?;
        self.asset_alias_events
            .bind(py)
            .call_method1("append", (event,))?;
        Ok(())
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> PyResult<bool> {
        let py = other.py();
        let Ok(other) = other.cast::<Self>() else {
            return Ok(false);
        };
        let other = other.borrow();
        Ok(
            self._partition_key_max_length == other._partition_key_max_length
                && self.key.bind(py).eq(&other.key)?
                && self.extra.bind(py).eq(&other.extra)?
                && self
                    .asset_alias_events
                    .bind(py)
                    .eq(&other.asset_alias_events)?
                && self.partition_keys.bind(py).eq(&other.partition_keys)?,
        )
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass, mapping)]
pub(super) struct OutletEventAccessors {
    #[pyo3(get, set)]
    _dict: Py<PyDict>,
}

#[pymethods]
impl OutletEventAccessors {
    #[new]
    pub(super) fn new(py: Python<'_>) -> Self {
        Self {
            _dict: PyDict::new(py).unbind(),
        }
    }

    fn __len__(&self, py: Python<'_>) -> usize {
        self._dict.bind(py).len()
    }
    fn __iter__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        iter_assets(self._dict.bind(py))
    }

    fn __getitem__<'py>(&self, key: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        let py = key.py();
        let key = lookup_key(&key)?;
        let entries = self._dict.bind(py);
        if let Some(entry) = entries.get_item(&key)? {
            return Ok(entry);
        }
        let entry = Bound::new(
            py,
            OutletEventAccessor::new(py, key.clone().unbind(), None, None, None, 250)?,
        )?
        .into_any();
        Ok(entries.call_method1("setdefault", (key, entry))?)
    }

    #[pyo3(signature = (*, name=None, uri=None))]
    fn for_asset<'py>(
        slf: &Bound<'py, Self>,
        name: Option<Bound<'py, PyAny>>,
        uri: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_asset(slf.as_any(), name, uri)
    }

    #[pyo3(signature = (*, name))]
    fn for_asset_alias<'py>(
        slf: &Bound<'py, Self>,
        name: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_alias(slf.as_any(), name)
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass, mapping)]
struct InletEventsAccessor {
    query: Py<PyDict>,
    cached: Option<Py<PyList>>,
}

impl InletEventsAccessor {
    fn query<'py>(
        slf: &Bound<'py, Self>,
        field: &str,
        value: impl IntoPyObject<'py>,
    ) -> PyResult<()> {
        let mut this = slf.borrow_mut();
        this.query.bind(slf.py()).set_item(field, value)?;
        this.cached = None;
        Ok(())
    }

    fn events<'py>(slf: &Bound<'py, Self>) -> PyResult<Bound<'py, PyList>> {
        let py = slf.py();
        let params = {
            let this = slf.borrow();
            if let Some(cached) = &this.cached {
                return Ok(cached.bind(py).clone());
            }
            this.query.bind(py).copy()?
        };
        let alias = params.call_method1("pop", ("alias_name",))?;
        let endpoint = if !alias.is_none() {
            params.del_item("name")?;
            params.del_item("uri")?;
            params.set_item("alias_name", alias)?;
            "GetAssetEventByAssetAlias"
        } else {
            if params.get_item("name")?.is_none_or(|name| name.is_none())
                && params.get_item("uri")?.is_none_or(|uri| uri.is_none())
            {
                return Err(PyValueError::new_err(
                    "Either asset_name or asset_uri must be provided",
                ));
            }
            "GetAssetEventByAsset"
        };
        if params
            .get_item("extra")?
            .is_some_and(|extra| extra.cast::<PyDict>().is_ok_and(|dict| dict.is_empty()))
        {
            params.set_item("extra", py.None())?;
        }
        let result = checked(request(endpoint, &params)?)?;
        let events = object(py, "builtins", "list")?
            .call1((result.call_method0("iter_asset_event_results")?,))?
            .cast_into::<PyList>()?;
        slf.borrow_mut().cached = Some(events.clone().unbind());
        Ok(events)
    }
}

#[pymethods]
impl InletEventsAccessor {
    #[new]
    #[pyo3(signature = (asset_name=None, asset_uri=None, alias_name=None))]
    fn new(
        py: Python<'_>,
        asset_name: Option<Py<PyAny>>,
        asset_uri: Option<Py<PyAny>>,
        alias_name: Option<Py<PyAny>>,
    ) -> PyResult<Self> {
        let query = PyDict::new(py);
        for (field, value) in [
            ("name", asset_name),
            ("uri", asset_uri),
            ("alias_name", alias_name),
        ] {
            query.set_item(field, value.unwrap_or_else(|| py.None()))?;
        }
        for field in [
            "after",
            "before",
            "limit",
            "partition_key",
            "partition_key_regexp_pattern",
        ] {
            query.set_item(field, py.None())?;
        }
        query.set_item("ascending", true)?;
        query.set_item("extra", PyDict::new(py))?;
        Ok(Self {
            query: query.unbind(),
            cached: None,
        })
    }

    fn after<'py>(slf: &Bound<'py, Self>, after: Bound<'py, PyAny>) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "after", after)?;
        Ok(slf.clone())
    }
    fn before<'py>(
        slf: &Bound<'py, Self>,
        before: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "before", before)?;
        Ok(slf.clone())
    }
    #[pyo3(signature = (ascending=true))]
    fn ascending<'py>(slf: &Bound<'py, Self>, ascending: bool) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "ascending", ascending)?;
        Ok(slf.clone())
    }
    fn limit<'py>(slf: &Bound<'py, Self>, limit: Bound<'py, PyAny>) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "limit", limit)?;
        Ok(slf.clone())
    }
    fn partition_key<'py>(
        slf: &Bound<'py, Self>,
        key: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "partition_key", key)?;
        Ok(slf.clone())
    }
    fn partition_key_regexp_pattern<'py>(
        slf: &Bound<'py, Self>,
        pattern: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, Self>> {
        Self::query(slf, "partition_key_regexp_pattern", pattern)?;
        Ok(slf.clone())
    }
    fn extra<'py>(
        slf: &Bound<'py, Self>,
        key: Bound<'py, PyAny>,
        value: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, Self>> {
        let mut this = slf.borrow_mut();
        this.query
            .bind(slf.py())
            .get_item("extra")?
            .expect("extra query exists")
            .set_item(key, value)?;
        this.cached = None;
        Ok(slf.clone())
    }
    fn __iter__<'py>(slf: &Bound<'py, Self>) -> PyResult<Bound<'py, PyAny>> {
        Ok(Self::events(slf)?.try_iter()?.into_any())
    }
    fn __len__(slf: &Bound<'_, Self>) -> PyResult<usize> {
        Ok(Self::events(slf)?.len())
    }
    fn __getitem__<'py>(
        slf: &Bound<'py, Self>,
        key: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        Self::events(slf)?.as_any().get_item(key)
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass, mapping)]
struct InletEventsAccessors {
    inlets: Py<PyAny>,
    assets: Py<PyDict>,
    aliases: Py<PyDict>,
}

#[pymethods]
impl InletEventsAccessors {
    #[new]
    fn new(inlets: Bound<'_, PyAny>) -> PyResult<Self> {
        let py = inlets.py();
        let assets = PyDict::new(py);
        let aliases = PyDict::new(py);
        for inlet in inlets.try_iter()? {
            let inlet = inlet?;
            if is_asset(&inlet, "Asset")? {
                assets.set_item(asset_key(&inlet)?, inlet)?;
            } else if is_asset(&inlet, "AssetAlias")? {
                aliases.set_item(alias_key(&inlet)?, inlet)?;
            } else if is_asset(&inlet, "AssetNameRef")? || is_asset(&inlet, "AssetUriRef")? {
                let asset = asset_from_ref(&inlet)?;
                assets.set_item(asset_key(&asset)?, asset)?;
            }
        }
        Ok(Self {
            inlets: inlets.unbind(),
            assets: assets.unbind(),
            aliases: aliases.unbind(),
        })
    }

    fn __iter__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(self.inlets.bind(py).try_iter()?.into_any())
    }
    fn __len__(&self, py: Python<'_>) -> PyResult<usize> {
        self.inlets.bind(py).len()
    }

    fn __getitem__<'py>(&self, key: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        let py = key.py();
        let entry = if key.is_instance_of::<PyInt>() {
            let entry = self.inlets.bind(py).get_item(&key)?;
            if !is_asset(&entry, "Asset")?
                && !is_asset(&entry, "AssetAlias")?
                && !is_asset(&entry, "AssetRef")?
            {
                return Err(PyIndexError::new_err(key.unbind()));
            }
            entry
        } else {
            key
        };
        let assets = self.assets.bind(py);
        let params = if is_asset(&entry, "Asset")? {
            let asset = assets.as_any().get_item(asset_key(&entry)?)?;
            fields(
                py,
                [
                    ("asset_name", asset.getattr("name")?),
                    ("asset_uri", asset.getattr("uri")?),
                ],
            )?
        } else if is_asset(&entry, "AssetAlias")? {
            let alias = self
                .aliases
                .bind(py)
                .as_any()
                .get_item(alias_key(&entry)?)?;
            fields(py, [("alias_name", alias.getattr("name")?)])?
        } else {
            let (field, param) = if is_asset(&entry, "AssetNameRef")? {
                ("name", "asset_name")
            } else if is_asset(&entry, "AssetUriRef")? {
                ("uri", "asset_uri")
            } else {
                return Err(PyTypeError::new_err(format!(
                    "`key` is of unknown type ({})",
                    entry.get_type().name()?
                )));
            };
            let value = entry.getattr(field)?;
            let mut found = false;
            for (key, _) in assets {
                if key.getattr(field)?.eq(&value)? {
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(PyKeyError::new_err(entry.unbind()));
            }
            fields(py, [(param, value)])?
        };
        object(py, MODULE_PATH, "InletEventsAccessor")?.call((), Some(&params))
    }

    #[pyo3(signature = (*, name=None, uri=None))]
    fn for_asset<'py>(
        slf: &Bound<'py, Self>,
        name: Option<Bound<'py, PyAny>>,
        uri: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_asset(slf.as_any(), name, uri)
    }

    #[pyo3(signature = (*, name))]
    fn for_asset_alias<'py>(
        slf: &Bound<'py, Self>,
        name: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_alias(slf.as_any(), name)
    }
}

#[pyclass(module = "airflow.sdk.execution_time.context", subclass, mapping)]
struct TriggeringAssetEventsAccessor {
    events: Py<PyDict>,
}

#[pymethods]
impl TriggeringAssetEventsAccessor {
    #[new]
    fn new(events: Py<PyDict>) -> Self {
        Self { events }
    }

    #[classmethod]
    fn build<'py>(
        cls: &Bound<'py, PyType>,
        events: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = events.py();
        let grouped = PyDict::new(py);
        let asset_key = asset_type(py, "AssetUniqueKey")?;
        let alias_key = asset_type(py, "AssetAliasUniqueKey")?;
        for event in events.try_iter()? {
            let event = event?;
            let asset = event.getattr("asset")?;
            let key = asset_key.call(
                (),
                Some(&fields(
                    py,
                    [
                        ("name", asset.getattr("name")?),
                        ("uri", asset.getattr("uri")?),
                    ],
                )?),
            )?;
            grouped
                .call_method1("setdefault", (key, PyList::empty(py)))?
                .call_method1("append", (&event,))?;
            for alias in event.getattr("source_aliases")?.try_iter()? {
                let key =
                    alias_key.call((), Some(&fields(py, [("name", alias?.getattr("name")?)])?))?;
                grouped
                    .call_method1("setdefault", (key, PyList::empty(py)))?
                    .call_method1("append", (&event,))?;
            }
        }
        cls.call1((grouped,))
    }

    fn __len__(&self, py: Python<'_>) -> usize {
        self.events.bind(py).len()
    }
    fn __iter__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        iter_assets(self.events.bind(py))
    }
    fn __getitem__<'py>(&self, key: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        self.events
            .bind(key.py())
            .as_any()
            .get_item(lookup_key(&key)?)
    }

    #[pyo3(signature = (*, name=None, uri=None))]
    fn for_asset<'py>(
        slf: &Bound<'py, Self>,
        name: Option<Bound<'py, PyAny>>,
        uri: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_asset(slf.as_any(), name, uri)
    }

    #[pyo3(signature = (*, name))]
    fn for_asset_alias<'py>(
        slf: &Bound<'py, Self>,
        name: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        by_alias(slf.as_any(), name)
    }
}

fn add_abc<T: PyTypeInfo>(module: &Bound<'_, PyModule>, abc: &str) -> PyResult<()> {
    let py = module.py();
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__slots__", ())?;
    let base = py.get_type::<T>();
    let name = base.name()?;
    let class = object(py, "abc", "ABCMeta")?.call1((
        &name,
        (base, object(py, "collections.abc", abc)?),
        namespace,
    ))?;
    module.add(name, class)
}

pub(super) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("_asset_ref_cache", PyDict::new(module.py()))?;
    module.add_class::<OutletEventAccessor>()?;
    add_abc::<OutletEventAccessors>(module, "Mapping")?;
    add_abc::<InletEventsAccessor>(module, "Sequence")?;
    add_abc::<InletEventsAccessors>(module, "Mapping")?;
    add_abc::<TriggeringAssetEventsAccessor>(module, "Mapping")
}
