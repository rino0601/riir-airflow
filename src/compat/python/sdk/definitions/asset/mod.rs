pub mod decorators;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{IntoPyDict, PyCFunction, PyDict, PyList, PyModule, PyString, PyTuple, PyType};
use pyo3::{PyTypeInfo, intern};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.asset";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn normalize_noop(parts: Bound<'_, PyAny>) -> Bound<'_, PyAny> {
    parts
}

fn normalizer<'py>(py: Python<'py>, scheme: &str) -> PyResult<Bound<'py, PyAny>> {
    if scheme == "file" {
        return py.import(MODULE_PATH)?.getattr("normalize_noop");
    }
    crate::compat::provider_runtime::handler(py, scheme)
}

#[pyfunction]
fn _sanitize_uri<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = value.py();
    let parse = py.import("urllib.parse")?;
    let uri = value.str()?;
    let parts = parse.call_method1("urlsplit", (&uri,))?;
    let scheme: String = parts.getattr("scheme")?.extract()?;
    if scheme.is_empty() || scheme.starts_with("x-") {
        return Ok(uri.into_any());
    }
    if scheme == "airflow" {
        return Err(PyValueError::new_err("Asset scheme 'airflow' is reserved"));
    }

    let mut netloc = parts.getattr("netloc")?;
    if parts.getattr("password")?.is_truthy()? {
        PyErr::warn(
            py,
            &pyo3::exceptions::PyUserWarning::type_object(py),
            c"An Asset URI should not contain a password. User info has been automatically dropped.",
            2,
        )?;
        netloc = netloc.call_method1("rpartition", ("@",))?.get_item(2)?;
    }

    let query = parts.getattr("query")?;
    let path = parts.getattr("path")?.call_method1("rstrip", ("/",))?;
    let fields = PyDict::new(py);
    fields.set_item("netloc", netloc)?;
    fields.set_item("fragment", "")?;
    fields.set_item(
        "path",
        if path.is_truthy()? {
            path
        } else {
            intern!(py, "/").clone().into_any()
        },
    )?;
    if query.is_truthy()? {
        let pairs = parse.call_method1("parse_qsl", (query,))?;
        pairs.call_method0("sort")?;
        fields.set_item("query", parse.call_method1("urlencode", (pairs,))?)?;
    }
    let parts = parts.call_method("_replace", (), Some(&fields))?;
    let handler = normalizer(py, &scheme)?;
    let parts = if handler.is_none() {
        parts
    } else {
        handler.call1((parts,))?
    };
    parse.call_method1("urlunsplit", (parts,))
}

#[pyfunction]
fn _normalized_uri<'py>(uri: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = uri.py();
    let parse = py.import("urllib.parse")?;
    let parts = parse.call_method1("urlsplit", (uri,))?;
    let scheme: String = parts.getattr("scheme")?.extract()?;
    if scheme.is_empty() {
        return Ok(py.None().into_bound(py));
    }
    let handler = normalizer(py, &scheme)?;
    if handler.is_none() {
        return Ok(py.None().into_bound(py));
    }
    match handler
        .call1((parts,))
        .and_then(|parts| parse.call_method1("urlunsplit", (parts,)))
    {
        Err(error) if error.is_instance_of::<PyValueError>(py) => Ok(py.None().into_bound(py)),
        result => result,
    }
}

fn validate_identifier(
    instance: &Bound<'_, PyAny>,
    attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
    required: bool,
) -> PyResult<()> {
    let problem = if !value.is_instance_of::<PyString>() {
        "must be a string"
    } else if value.len()? > 1500 {
        "cannot exceed 1500 characters"
    } else if value.call_method0("isspace")?.is_truthy()? {
        "cannot be just whitespace"
    } else if required && !value.is_truthy()? {
        "cannot be empty"
    } else if !value.call_method0("isascii")?.is_truthy()?
        && instance
            .py()
            .import(MODULE_PATH)?
            .getattr("SQL_ALCHEMY_CONN")?
            .call_method1("startswith", ("mysql",))?
            .is_truthy()?
    {
        "must only consist of ASCII characters"
    } else {
        return Ok(());
    };
    let class = instance.get_type().name()?;
    let field = attribute.getattr("name")?;
    Err(PyValueError::new_err(format!("{class} {field} {problem}")))
}

#[pyfunction]
fn _identifier(
    instance: &Bound<'_, PyAny>,
    attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    validate_identifier(instance, attribute, value, false)
}

#[pyfunction]
fn _nonempty_identifier(
    instance: &Bound<'_, PyAny>,
    attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    validate_identifier(instance, attribute, value, true)
}

#[pyfunction]
fn _asset_name(
    instance: &Bound<'_, PyAny>,
    attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    validate_identifier(instance, attribute, value, true)?;
    if value.eq("self")? || value.eq("context")? {
        return Err(PyValueError::new_err(format!(
            "prohibited name for asset: {value}"
        )));
    }
    Ok(())
}

#[pyfunction]
fn _watcher_trigger(
    _instance: &Bound<'_, PyAny>,
    _attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let base = value
        .py()
        .import("airflow.triggers.base")?
        .getattr("BaseEventTrigger")?;
    if !value.is_instance(&base)? {
        return Err(PyValueError::new_err(
            "Asset watcher trigger must inherit BaseEventTrigger",
        ));
    }
    Ok(())
}

#[pyfunction]
fn _extra_default(value: Bound<'_, PyAny>) -> Bound<'_, PyAny> {
    if value.is_none() {
        PyDict::new(value.py()).into_any()
    } else {
        value
    }
}

#[pyfunction(signature = (instance, name=None, uri=None, *, group=None, extra=None, watchers=None, access_control=None))]
fn _initialize(
    instance: &Bound<'_, PyAny>,
    name: Option<&Bound<'_, PyAny>>,
    uri: Option<&Bound<'_, PyAny>>,
    group: Option<&Bound<'_, PyAny>>,
    extra: Option<&Bound<'_, PyAny>>,
    watchers: Option<&Bound<'_, PyAny>>,
    access_control: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let (name, uri) = match (name, uri) {
        (None, None) => {
            return Err(PyTypeError::new_err(
                "Asset() requires either 'name' or 'uri'",
            ));
        }
        (None, Some(uri)) => (uri.str()?.into_any(), uri.clone()),
        (Some(name), None) => (name.clone(), name.clone()),
        (Some(name), Some(uri)) => (name.clone(), uri.clone()),
    };
    let kwargs = PyDict::new(instance.py());
    for (field, value) in [
        ("group", group),
        ("extra", extra),
        ("watchers", watchers),
        ("access_control", access_control),
    ] {
        if let Some(value) = value {
            kwargs.set_item(field, value)?;
        }
    }
    instance.call_method("__attrs_init__", (name, uri), Some(&kwargs))?;
    Ok(())
}

#[pyfunction(signature = (*, name=None, uri=None), text_signature = "(*, name='', uri='')")]
fn _reference<'py>(
    py: Python<'py>,
    name: Option<&Bound<'py, PyAny>>,
    uri: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let empty = PyString::new(py, "");
    let name = name.unwrap_or(empty.as_any());
    let uri = uri.unwrap_or(empty.as_any());
    let module = py.import(MODULE_PATH)?;
    match (name.is_truthy()?, uri.is_truthy()?) {
        (true, true) => Err(PyTypeError::new_err(
            "Asset reference must be made to either name or URI, not both",
        )),
        (false, false) => Err(PyTypeError::new_err(
            "Asset reference expects keyword argument 'name' or 'uri'",
        )),
        (true, false) => module.getattr("AssetNameRef")?.call1((name,)),
        (false, true) => module.getattr("AssetUriRef")?.call1((uri,)),
    }
}

fn asset_fields<'py>(
    asset: &Bound<'py, PyAny>,
    base: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = asset.py();
    let attrs = py.import("attrs")?;
    let fields = attrs.call_method1("fields_dict", (base,))?;
    let filter = attrs
        .getattr("filters")?
        .getattr("include")?
        .call1(PyTuple::new(
            py,
            fields.try_iter()?.collect::<PyResult<Vec<_>>>()?,
        )?)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("filter", filter)?;
    attrs.call_method("asdict", (asset,), Some(&kwargs))
}

#[pyfunction]
fn _asset_eq<'py>(
    instance: &Bound<'py, PyAny>,
    other: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = instance.py();
    let base = py.import(MODULE_PATH)?.getattr("Asset")?;
    if !other.is_instance(&base)? {
        return Ok(py.NotImplemented().into_bound(py));
    }
    Ok(pyo3::types::PyBool::new(
        py,
        asset_fields(instance, &base)?.eq(asset_fields(other, &base)?)?,
    )
    .to_owned()
    .into_any())
}

#[pyfunction]
fn _asset_hash(instance: &Bound<'_, PyAny>) -> PyResult<isize> {
    let py = instance.py();
    let base = py.import(MODULE_PATH)?.getattr("Asset")?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("sort_keys", true)?;
    py.import("json")?
        .call_method("dumps", (asset_fields(instance, &base)?,), Some(&kwargs))?
        .hash()
}

#[pyfunction]
fn _combine<'py>(
    condition: &Bound<'py, PyAny>,
    other: &Bound<'py, PyAny>,
    kind: &str,
    extend: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let py = condition.py();
    let module = py.import(MODULE_PATH)?;
    if !other.is_instance(&module.getattr("BaseAsset")?)? {
        return Ok(py.NotImplemented().into_bound(py));
    }
    let mut objects = if extend {
        condition
            .getattr("objects")?
            .try_iter()?
            .collect::<PyResult<Vec<_>>>()?
    } else {
        vec![condition.clone()]
    };
    objects.push(other.clone());
    module.getattr(kind)?.call1(PyTuple::new(py, objects)?)
}

#[pyfunction(signature = (instance, *objects))]
fn _condition_init(instance: &Bound<'_, PyAny>, objects: &Bound<'_, PyTuple>) -> PyResult<()> {
    let base = instance.py().import(MODULE_PATH)?.getattr("BaseAsset")?;
    for object in objects {
        if !object.is_instance(&base)? {
            return Err(PyTypeError::new_err(
                "expect asset expressions in condition",
            ));
        }
    }
    instance.setattr("objects", objects)
}

#[pyfunction]
fn _requires_batching(objects: &Bound<'_, PyAny>, conjunction: bool) -> PyResult<bool> {
    if conjunction && objects.len()? > 1 {
        return Ok(true);
    }
    for object in objects.try_iter()? {
        if object?.getattr("requires_batching")?.is_truthy()? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[pyfunction]
fn _profile_key(profile: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let name = profile.getattr("name")?;
    let uri = profile.getattr("uri")?;
    let (name, uri) = match (name.is_truthy()?, uri.is_truthy()?) {
        (true, true) => (name, uri),
        (true, false) => (name.clone(), name),
        (false, true) => (uri.clone(), uri),
        (false, false) => return Err(PyValueError::new_err("name and uri cannot both be empty")),
    };
    Ok(profile
        .py()
        .import(MODULE_PATH)?
        .getattr("AssetUniqueKey")?
        .call1((name, uri))?
        .unbind())
}

#[pyfunction]
fn key_from_asset<'py>(
    cls: &Bound<'py, PyAny>,
    asset: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = PyDict::new(cls.py());
    kwargs.set_item("name", asset.getattr("name")?)?;
    kwargs.set_item("uri", asset.getattr("uri")?)?;
    cls.call((), Some(&kwargs))
}

#[pyfunction]
fn key_to_asset<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = PyDict::new(instance.py());
    kwargs.set_item("name", instance.getattr("name")?)?;
    kwargs.set_item("uri", instance.getattr("uri")?)?;
    instance
        .py()
        .import(MODULE_PATH)?
        .getattr("Asset")?
        .call((), Some(&kwargs))
}

#[pyfunction]
fn key_from_alias<'py>(
    cls: &Bound<'py, PyAny>,
    asset_alias: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = PyDict::new(cls.py());
    kwargs.set_item("name", asset_alias.getattr("name")?)?;
    cls.call((), Some(&kwargs))
}

#[pyfunction]
fn key_to_alias<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let kwargs = PyDict::new(instance.py());
    kwargs.set_item("name", instance.getattr("name")?)?;
    instance
        .py()
        .import(MODULE_PATH)?
        .getattr("AssetAlias")?
        .call((), Some(&kwargs))
}

#[pyfunction]
fn base_requires_batching(_instance: &Bound<'_, PyAny>) -> bool {
    false
}

#[pyfunction]
fn asset_path<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    instance.getattr("uri")
}

#[pyfunction]
fn normalized_asset_uri<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    _normalized_uri(&instance.getattr("uri")?)
}

#[pyfunction]
fn asset_or<'py>(
    instance: &Bound<'py, PyAny>,
    other: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    _combine(instance, other, "AssetAny", false)
}

#[pyfunction]
fn asset_and<'py>(
    instance: &Bound<'py, PyAny>,
    other: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    _combine(instance, other, "AssetAll", false)
}

#[pyfunction]
fn append_or<'py>(
    instance: &Bound<'py, PyAny>,
    other: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    _combine(instance, other, "AssetAny", true)
}

#[pyfunction]
fn append_and<'py>(
    instance: &Bound<'py, PyAny>,
    other: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    _combine(instance, other, "AssetAll", true)
}

#[pyfunction]
fn condition_eq<'py>(
    instance: &Bound<'py, PyAny>,
    other: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if !other.is_instance(instance.get_type().as_any())? {
        return Ok(instance.py().NotImplemented().into_bound(instance.py()));
    }
    instance
        .getattr("objects")?
        .rich_compare(other.getattr("objects")?, pyo3::basic::CompareOp::Eq)
}

#[pyfunction]
fn condition_hash(instance: &Bound<'_, PyAny>) -> PyResult<isize> {
    instance
        .py()
        .get_type::<PyTuple>()
        .call1((instance.getattr("objects")?,))?
        .hash()
}

#[pyfunction]
fn condition_requires_batching(instance: &Bound<'_, PyAny>) -> PyResult<bool> {
    _requires_batching(&instance.getattr("objects")?, false)
}

#[pyfunction]
fn all_requires_batching(instance: &Bound<'_, PyAny>) -> PyResult<bool> {
    _requires_batching(&instance.getattr("objects")?, true)
}

fn condition_repr<'py>(instance: &Bound<'py, PyAny>, format: &str) -> PyResult<Bound<'py, PyAny>> {
    let py = instance.py();
    let members = py.import("builtins")?.call_method1(
        "map",
        (py.get_type::<PyString>(), instance.getattr("objects")?),
    )?;
    let joined = PyString::new(py, ", ").call_method1("join", (members,))?;
    PyString::new(py, format).call_method1("format", (joined,))
}

#[pyfunction]
fn any_repr<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    condition_repr(instance, "AssetAny({})")
}

#[pyfunction]
fn all_repr<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    condition_repr(instance, "AssetAll({})")
}

// Module-level PyO3 functions need a descriptor to bind an instance.
#[pyclass(module = "airflow.sdk.definitions.asset")]
struct AssetMethod {
    function: Py<PyCFunction>,
}

#[pymethods]
impl AssetMethod {
    fn __get__<'py>(
        slf: &Bound<'py, Self>,
        instance: Option<&Bound<'py, PyAny>>,
        _owner: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        match instance {
            Some(instance) => slf
                .py()
                .import("types")?
                .getattr("MethodType")?
                .call1((slf, instance)),
            None => Ok(slf.as_any().clone()),
        }
    }

    #[getter]
    fn __signature__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        py.import("inspect")?
            .call_method1("signature", (self.function.bind(py),))
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn __call__<'py>(
        &self,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.function.bind(args.py()).call(args, kwargs)
    }
}

fn register_class<'py>(
    module: &Bound<'py, PyModule>,
    name: &str,
    bases: &[&Bound<'py, PyAny>],
    doc: &str,
    annotations: &[(&str, &str)],
    namespace: &Bound<'py, PyDict>,
    attrs_options: Option<&[(&str, bool)]>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    namespace.set_item("__module__", module.name()?)?;
    namespace.set_item("__doc__", doc)?;
    if !annotations.is_empty() {
        namespace.set_item("__annotations__", annotations.into_py_dict(py)?)?;
    }
    let class = py
        .get_type::<PyType>()
        .call1((name, PyTuple::new(py, bases)?, namespace))?;
    let class = match attrs_options {
        Some(options) if options.is_empty() => {
            py.import("attrs")?.call_method1("define", (class,))?
        }
        Some(options) => {
            py.import("attrs")?
                .call_method("define", (class,), Some(&options.into_py_dict(py)?))?
        }
        None => class,
    };
    module.add(name, &class)?;
    Ok(class)
}

#[pyfunction]
fn validate_teams(
    _instance: &Bound<'_, PyAny>,
    attribute: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    if value.is_none() {
        return Ok(());
    }
    for entry in value.try_iter()? {
        let entry = entry?;
        if !entry.is_instance_of::<PyString>()
            || !entry.is_truthy()?
            || entry.call_method0("isspace")?.is_truthy()?
        {
            return Err(PyValueError::new_err(format!(
                "Each entry in {} must be a non-empty string",
                attribute.getattr("name")?
            )));
        }
    }
    Ok(())
}

fn register_access_control<'py>(
    module: &Bound<'py, PyModule>,
    attrs: &Bound<'py, PyModule>,
    builtins: &Bound<'py, PyModule>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let namespace = PyDict::new(py);
    let field = attrs.getattr("field")?;
    let validator = wrap_pyfunction!(validate_teams, module)?;
    for (name, key, default) in [
        ("producer_teams", "factory", builtins.getattr("list")?),
        ("consumer_teams", "default", py.None().into_bound(py)),
    ] {
        let options = [(key, default)].into_py_dict(py)?;
        options.set_item("validator", &validator)?;
        namespace.set_item(name, field.call((), Some(&options))?)?;
    }
    let options = [("default", true)].into_py_dict(py)?;
    let validators = attrs.getattr("validators")?;
    options.set_item(
        "validator",
        validators.call_method1("instance_of", (builtins.getattr("bool")?,))?,
    )?;
    namespace.set_item("allow_global", field.call((), Some(&options))?)?;
    register_class(
        module,
        "AssetAccessControl",
        &[],
        "Access control configuration for an Asset.",
        &[
            ("producer_teams", "list[str]"),
            ("consumer_teams", "list[str] | None"),
            ("allow_global", "bool"),
        ],
        &namespace,
        Some(&[]),
    )
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let attrs = py.import("attrs")?;
    let builtins = py.import("builtins")?;
    let typing = py.import("typing")?;
    let access_control = register_access_control(module, &attrs, &builtins)?;
    module.add("ClassVar", typing.getattr("ClassVar")?)?;
    module.add(
        "Collection",
        py.import("collections.abc")?.getattr("Collection")?,
    )?;
    module.add_function(wrap_pyfunction!(normalize_noop, module)?)?;
    module.add_function(wrap_pyfunction!(__getattr__, module)?)?;
    module.add(
        "__all__",
        PyList::new(
            py,
            [
                "Asset",
                "AssetAccessControl",
                "Dataset",
                "Model",
                "AssetAlias",
                "AssetAll",
                "AssetAny",
                "AssetNameRef",
                "AssetRef",
                "AssetUriRef",
                "AssetWatcher",
            ],
        )?,
    )?;

    let method = |function: Bound<'_, PyCFunction>| {
        Bound::new(
            py,
            AssetMethod {
                function: function.unbind(),
            },
        )
    };
    let property = builtins.getattr("property")?;
    let classmethod = builtins.getattr("classmethod")?;
    let staticmethod = builtins.getattr("staticmethod")?;
    let field = attrs.getattr("field")?;

    let namespace = PyDict::new(py);
    namespace.set_item(
        "from_asset",
        classmethod.call1((wrap_pyfunction!(key_from_asset, module)?,))?,
    )?;
    namespace.set_item("to_asset", method(wrap_pyfunction!(key_to_asset, module)?)?)?;
    namespace.set_item(
        "from_profile",
        staticmethod.call1((wrap_pyfunction!(_profile_key, module)?,))?,
    )?;
    let key = register_class(
        module,
        "AssetUniqueKey",
        &[],
        "Columns to identify an unique asset.\n\n:meta private:",
        &[("name", "str"), ("uri", "str")],
        &namespace,
        Some(&[("frozen", true)]),
    )?;
    let namespace = PyDict::new(py);
    namespace.set_item(
        "from_asset_alias",
        classmethod.call1((wrap_pyfunction!(key_from_alias, module)?,))?,
    )?;
    namespace.set_item(
        "to_asset_alias",
        method(wrap_pyfunction!(key_to_alias, module)?)?,
    )?;
    let alias_key = register_class(
        module,
        "AssetAliasUniqueKey",
        &[],
        "Columns to identify an unique asset alias.\n\n:meta private:",
        &[("name", "str")],
        &namespace,
        Some(&[("frozen", true)]),
    )?;
    module.add(
        "BaseAssetUniqueKey",
        key.call_method1("__or__", (alias_key,))?,
    )?;

    let namespace = PyDict::new(py);
    namespace.set_item(
        "requires_batching",
        property.call1((wrap_pyfunction!(base_requires_batching, module)?,))?,
    )?;
    namespace.set_item("__or__", method(wrap_pyfunction!(asset_or, module)?)?)?;
    namespace.set_item("__and__", method(wrap_pyfunction!(asset_and, module)?)?)?;
    let base = register_class(
        module,
        "BaseAsset",
        &[],
        "Protocol for all asset triggers to use in ``DAG(schedule=...)``.\n\n:meta private:",
        &[],
        &namespace,
        None,
    )?;

    let namespace = PyDict::new(py);
    let options = [("validator", wrap_pyfunction!(_watcher_trigger, module)?)].into_py_dict(py)?;
    namespace.set_item("trigger", field.call((), Some(&options))?)?;
    register_class(
        module,
        "AssetWatcher",
        &[],
        "A representation of an asset watcher. The name uniquely identifies the watch.",
        &[("name", "str"), ("trigger", "BaseEventTrigger")],
        &namespace,
        Some(&[]),
    )?;

    let namespace = PyDict::new(py);
    namespace.set_item("__init__", method(wrap_pyfunction!(_initialize, module)?)?)?;
    namespace.set_item(
        "ref",
        staticmethod.call1((wrap_pyfunction!(_reference, module)?,))?,
    )?;
    namespace.set_item("__fspath__", method(wrap_pyfunction!(asset_path, module)?)?)?;
    namespace.set_item("__eq__", method(wrap_pyfunction!(_asset_eq, module)?)?)?;
    namespace.set_item("__hash__", method(wrap_pyfunction!(_asset_hash, module)?)?)?;
    namespace.set_item(
        "normalized_uri",
        property.call1((
            wrap_pyfunction!(normalized_asset_uri, module)?,
            py.None(),
            py.None(),
            "Return the provider-normalized URI when available.",
        ))?,
    )?;
    namespace.set_item("asset_type", "asset")?;
    namespace.set_item("__version__", 1)?;

    let options = PyDict::new(py);
    options.set_item("validator", [wrap_pyfunction!(_asset_name, module)?])?;
    namespace.set_item("name", field.call((), Some(&options))?)?;
    let options = PyDict::new(py);
    options.set_item(
        "validator",
        [wrap_pyfunction!(_nonempty_identifier, module)?],
    )?;
    options.set_item("converter", wrap_pyfunction!(_sanitize_uri, module)?)?;
    namespace.set_item("uri", field.call((), Some(&options))?)?;
    let options = PyDict::new(py);
    let factory_options = [("takes_self", true)].into_py_dict(py)?;
    let attrgetter = py
        .import("operator")?
        .call_method1("attrgetter", ("asset_type",))?;
    options.set_item(
        "default",
        attrs.call_method("Factory", (attrgetter,), Some(&factory_options))?,
    )?;
    options.set_item("validator", [wrap_pyfunction!(_identifier, module)?])?;
    namespace.set_item("group", field.call((), Some(&options))?)?;
    let options = PyDict::new(py);
    options.set_item("factory", builtins.getattr("dict")?)?;
    options.set_item("converter", wrap_pyfunction!(_extra_default, module)?)?;
    namespace.set_item("extra", field.call((), Some(&options))?)?;
    for (name, factory) in [
        ("watchers", builtins.getattr("list")?),
        ("access_control", access_control),
    ] {
        let options = [("factory", factory)].into_py_dict(py)?;
        namespace.set_item(name, field.call((), Some(&options))?)?;
    }
    let asset = register_class(
        module,
        "Asset",
        &[&py.import("os")?.getattr("PathLike")?, &base],
        "A representation of data asset dependencies between workflows.",
        &[
            ("name", "str"),
            ("uri", "str"),
            ("group", "str"),
            ("extra", "dict[str, JsonValue]"),
            ("watchers", "list[AssetWatcher]"),
            ("access_control", "AssetAccessControl"),
            ("asset_type", "ClassVar[str]"),
            ("__version__", "ClassVar[int]"),
        ],
        &namespace,
        Some(&[("init", false), ("unsafe_hash", false)]),
    )?;

    let reference = register_class(
        module,
        "AssetRef",
        &[&base],
        "Reference to an asset.\n\nThis class is not intended to be instantiated directly. Call ``Asset.ref`` instead to create one of the subclasses.\n\n:meta private:",
        &[],
        &PyDict::new(py),
        None,
    )?;
    for (name, doc, attribute) in [
        ("AssetNameRef", "Name reference to an asset.", "name"),
        ("AssetUriRef", "URI reference to an asset.", "uri"),
    ] {
        register_class(
            module,
            name,
            &[&reference],
            doc,
            &[(attribute, "str")],
            &PyDict::new(py),
            Some(&[("hash", true)]),
        )?;
    }
    for (name, kind, doc) in [
        (
            "Dataset",
            "dataset",
            "A representation of dataset dependencies between workflows.",
        ),
        (
            "Model",
            "model",
            "A representation of model dependencies between workflows.",
        ),
    ] {
        let namespace = [("asset_type", kind)].into_py_dict(py)?;
        register_class(
            module,
            name,
            &[&asset],
            doc,
            &[("asset_type", "ClassVar[str]")],
            &namespace,
            None,
        )?;
    }

    let namespace = PyDict::new(py);
    let options =
        [("validator", wrap_pyfunction!(_nonempty_identifier, module)?)].into_py_dict(py)?;
    namespace.set_item("name", field.call((), Some(&options))?)?;
    let options = PyDict::new(py);
    options.set_item("kw_only", true)?;
    options.set_item("default", "asset")?;
    options.set_item("validator", wrap_pyfunction!(_identifier, module)?)?;
    namespace.set_item("group", field.call((), Some(&options))?)?;
    register_class(
        module,
        "AssetAlias",
        &[&base],
        "A representation of an asset alias.\n\nAn asset alias can be used to create assets at task execution time.",
        &[("name", "str"), ("group", "str")],
        &namespace,
        Some(&[("hash", true)]),
    )?;

    let namespace = PyDict::new(py);
    namespace.set_item(
        "__init__",
        method(wrap_pyfunction!(_condition_init, module)?)?,
    )?;
    namespace.set_item("__eq__", method(wrap_pyfunction!(condition_eq, module)?)?)?;
    namespace.set_item(
        "__hash__",
        method(wrap_pyfunction!(condition_hash, module)?)?,
    )?;
    namespace.set_item(
        "requires_batching",
        property.call1((wrap_pyfunction!(condition_requires_batching, module)?,))?,
    )?;
    let condition = register_class(
        module,
        "AssetBooleanCondition",
        &[&base],
        "Base class for asset boolean logic.\n\n:meta private:",
        &[("objects", "Collection[BaseAsset]")],
        &namespace,
        None,
    )?;

    let namespace = PyDict::new(py);
    namespace.set_item("__or__", method(wrap_pyfunction!(append_or, module)?)?)?;
    namespace.set_item("__repr__", method(wrap_pyfunction!(any_repr, module)?)?)?;
    register_class(
        module,
        "AssetAny",
        &[&condition],
        "Use to combine assets schedule references in an \"or\" relationship.",
        &[],
        &namespace,
        None,
    )?;
    let namespace = PyDict::new(py);
    namespace.set_item("__and__", method(wrap_pyfunction!(append_and, module)?)?)?;
    namespace.set_item("__repr__", method(wrap_pyfunction!(all_repr, module)?)?)?;
    namespace.set_item(
        "requires_batching",
        property.call1((wrap_pyfunction!(all_requires_batching, module)?,))?,
    )?;
    namespace.set_item("agg_func", builtins.getattr("all")?)?;
    register_class(
        module,
        "AssetAll",
        &[&condition],
        "Use to combine assets schedule references in an \"and\" relationship.",
        &[],
        &namespace,
        None,
    )?;
    register_class(
        module,
        "AssetAliasEvent",
        &[&attrs.getattr("AttrsInstance")?],
        "Representation of asset event to be triggered by an asset alias.",
        &[
            ("source_alias_name", "str"),
            ("dest_asset_key", "AssetUniqueKey"),
            ("dest_asset_extra", "dict[str, JsonValue]"),
            ("extra", "dict[str, JsonValue]"),
        ],
        &PyDict::new(py),
        Some(&[]),
    )?;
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

#[pyfunction(pass_module)]
fn __getattr__<'py>(module: &Bound<'py, PyModule>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let value = match name {
        "SQL_ALCHEMY_CONN" => {
            let conf = py.import("airflow.sdk.configuration")?.getattr("conf")?;
            let options = [("fallback", "NOT AVAILABLE")].into_py_dict(py)?;
            conf.call_method("get", ("database", name), Some(&options))?
        }
        _ => return Err(pyo3::exceptions::PyAttributeError::new_err(name.to_owned())),
    };
    module.setattr(name, &value)?;
    Ok(value)
}
