use pyo3::exceptions::{PyException, PyTypeError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{IntoPyDict, PyCFunction, PyDict, PyList, PyTuple, PyType};

use crate::compat::class::native_method;

pub const MODULE_PATH: &str = "airflow.sdk.lineage";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

fn initialize(collector: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = collector.py();
    // Provider common.compat checks for _extra before applying its legacy polyfill.
    for name in ["_inputs", "_outputs", "_extra"] {
        collector.setattr(name, PyDict::new(py))?;
    }
    collector.setattr(
        "_asset_factories",
        crate::compat::provider_runtime::factories(py)?,
    )
}

fn create_asset_impl<'py>(
    collector: &Bound<'py, PyAny>,
    scheme: &Bound<'py, PyAny>,
    uri: &Bound<'py, PyAny>,
    name: &Bound<'py, PyAny>,
    group: &Bound<'py, PyAny>,
    asset_kwargs: &Bound<'py, PyAny>,
    asset_extra: &Bound<'py, PyAny>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let py = collector.py();
    if uri.is_truthy()? || name.is_truthy()? {
        let kwargs = PyDict::new(py);
        for (key, value) in [
            ("uri", uri),
            ("name", name),
            ("group", group),
            ("extra", asset_extra),
        ] {
            if value.is_truthy()? {
                kwargs.set_item(key, value)?;
            }
        }
        return Ok(Some(
            py.import("airflow.sdk.definitions.asset")?
                .getattr("Asset")?
                .call((), Some(&kwargs))?,
        ));
    }
    if !scheme.is_truthy()? {
        collector.getattr("log")?.call_method1(
            "debug",
            ("Missing required parameter: either 'uri' or 'scheme' must be provided to create an asset.",),
        )?;
        return Ok(None);
    }
    let factory = collector
        .getattr("_asset_factories")?
        .call_method1("get", (scheme,))?;
    if !factory.is_truthy()? {
        collector.getattr("log")?.call_method1(
            "debug",
            (
                "Unsupported scheme: %s. Please provide a valid URI to create an asset.",
                scheme,
            ),
        )?;
        return Ok(None);
    }
    let empty_kwargs = PyDict::new(py);
    let asset_kwargs = if asset_kwargs.is_truthy()? {
        asset_kwargs
    } else {
        empty_kwargs.as_any()
    };
    let result = (|| {
        let kwargs = PyDict::new(py);
        if let Ok(dict) = asset_kwargs.cast::<PyDict>()
            && (asset_kwargs.is_exact_instance_of::<PyDict>()
                || asset_kwargs
                    .get_type()
                    .getattr("__iter__")?
                    .is(py.get_type::<PyDict>().getattr("__iter__")?))
        {
            kwargs.update(dict.as_mapping())?;
        } else {
            // Python expands a mapping's keys before reading the corresponding values.
            let keys = py
                .get_type::<PyList>()
                .call1((asset_kwargs.call_method0("keys")?,))?;
            for key in keys.try_iter()? {
                let key = key?;
                if kwargs.contains(&key)? {
                    return Err(PyTypeError::new_err("duplicate asset factory keyword"));
                }
                kwargs.set_item(&key, asset_kwargs.get_item(&key)?)?;
            }
        }
        if kwargs.contains("extra")? {
            return Err(PyTypeError::new_err(
                "duplicate asset factory keyword 'extra'",
            ));
        }
        kwargs.set_item("extra", asset_extra)?;
        factory.call((), Some(&kwargs))
    })();
    match result {
        Ok(asset) => Ok(Some(asset)),
        Err(error) if error.is_instance_of::<PyException>(py) => {
            collector.getattr("log")?.call_method1(
                "debug",
                (
                    "Failed to create asset. Skipping. Error: %s",
                    error.value(py),
                ),
            )?;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn fingerprint<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = value.py();
    let options = PyDict::new(py);
    options.set_item("sort_keys", true)?;
    options.set_item("default", py.get_type::<pyo3::types::PyString>())?;
    let serialized = py
        .import("json")?
        .getattr("dumps")?
        .call((value,), Some(&options))?;
    let options = PyDict::new(py);
    options.set_item("usedforsecurity", false)?;
    py.import("hashlib")?
        .getattr("md5")?
        .call((serialized.call_method0("encode")?,), Some(&options))?
        .call_method0("hexdigest")
}

fn capacity_reached(
    collector: &Bound<'_, PyAny>,
    entries: &Bound<'_, PyDict>,
    limit: &Bound<'_, PyAny>,
    category: &str,
    after_insert: bool,
) -> PyResult<bool> {
    let length = entries.len().into_pyobject(entries.py())?.into_any();
    let (reached, level, suffix) = if after_insert {
        (length.eq(limit)?, "warning", "Skipping subsequent inputs.")
    } else {
        (length.ge(limit)?, "debug", "Skipping.")
    };
    if reached {
        collector.getattr("log")?.call_method1(
            level,
            (format!("Maximum number of {category} exceeded. {suffix}"),),
        )?;
    }
    Ok(reached)
}

fn record<'py>(
    entries: &Bound<'py, PyDict>,
    key: &Bound<'py, PyAny>,
    payload: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let (payload, count) = match entries.get_item(key)? {
        Some(entry) => {
            let (original, count): (Bound<'_, PyAny>, usize) = entry.extract()?;
            (original, count + 1)
        }
        None => (payload.clone(), 1),
    };
    entries.set_item(key, (payload, count))
}

fn add_asset<'py>(
    module: &Bound<'py, PyModule>,
    collector: &Bound<'py, PyAny>,
    input: bool,
    context: &Bound<'py, PyAny>,
    asset_options: &Bound<'py, PyDict>,
) -> PyResult<()> {
    let (attribute, category) = if input {
        ("_inputs", "asset inputs")
    } else {
        ("_outputs", "asset outputs")
    };
    let entries = collector.getattr(attribute)?.cast_into::<PyDict>()?;
    let limit = module.getattr("MAX_COLLECTED_ASSETS")?;
    if capacity_reached(collector, &entries, &limit, category, false)? {
        return Ok(());
    }
    let asset = collector.call_method("create_asset", (), Some(asset_options))?;
    if asset.is_truthy()? {
        let py = collector.py();
        let key = (
            asset.getattr("uri")?.str()?,
            fingerprint(&asset.getattr("extra")?)?,
            context.as_ptr() as usize,
        )
            .into_pyobject(py)?;
        let payload = (&asset, context).into_pyobject(py)?;
        record(&entries, key.as_any(), payload.as_any())?;
    }
    capacity_reached(collector, &entries, &limit, category, true)?;
    Ok(())
}

/// Record additional metadata in the supplied context.
#[pyfunction(pass_module, text_signature = "(self, context, key, value)")]
fn add_extra<'py>(
    module: &Bound<'py, PyModule>,
    collector: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let entries = collector.getattr("_extra")?.cast_into::<PyDict>()?;
    let limit = module.getattr("MAX_COLLECTED_EXTRA")?;
    if capacity_reached(collector, &entries, &limit, "extra", false)? {
        return Ok(());
    }
    if !key.is_truthy()? || !value.is_truthy()? {
        collector.getattr("log")?.call_method1(
            "debug",
            ("Missing required parameter: both 'key' and 'value' must be provided.",),
        )?;
        return Ok(());
    }
    let py = collector.py();
    let entry_key =
        (key.str()?, fingerprint(value)?, context.as_ptr() as usize).into_pyobject(py)?;
    let payload = (key, value, context).into_pyobject(py)?;
    record(&entries, entry_key.as_any(), payload.as_any())?;
    capacity_reached(collector, &entries, &limit, "extra", true)?;
    Ok(())
}

fn snapshot_entries<'py>(
    collector: &Bound<'py, PyAny>,
    attribute: &str,
    record_type: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyList>> {
    let entries = collector.getattr(attribute)?.cast_into::<PyDict>()?;
    let result = PyList::empty(collector.py());
    for entry in entries.values() {
        let (payload, count): (Bound<'_, PyAny>, usize) = entry.extract()?;
        let info = if attribute == "_extra" {
            let (key, value, context): (Bound<'_, PyAny>, Bound<'_, PyAny>, Bound<'_, PyAny>) =
                payload.extract()?;
            record_type.call1((key, value, count, context))?
        } else {
            let (asset, context): (Bound<'_, PyAny>, Bound<'_, PyAny>) = payload.extract()?;
            record_type.call1((asset, count, context))?
        };
        result.append(info)?;
    }
    Ok(result)
}

/// Return a snapshot of the current lineage.
#[pyfunction(pass_module, text_signature = "(self)")]
fn snapshot<'py>(
    module: &Bound<'py, PyModule>,
    collector: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let asset_lineage = module.getattr("AssetLineageInfo")?;
    let extra_lineage = module.getattr("ExtraLineageInfo")?;
    module.getattr("HookLineage")?.call1((
        snapshot_entries(collector, "_inputs", &asset_lineage)?,
        snapshot_entries(collector, "_outputs", &asset_lineage)?,
        snapshot_entries(collector, "_extra", &extra_lineage)?,
    ))
}

/// Return whether any lineage has been recorded.
#[pyfunction(text_signature = "(self)")]
fn has_collected(collector: &Bound<'_, PyAny>) -> PyResult<bool> {
    for attribute in ["_inputs", "_outputs", "_extra"] {
        if collector.getattr(attribute)?.is_truthy()? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[pyfunction(pass_module, text_signature = "(self)")]
fn disabled_snapshot<'py>(
    module: &Bound<'py, PyModule>,
    collector: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    collector.getattr("log")?.call_method1(
        "debug",
        ("Data lineage tracking is disabled. Register a hook lineage reader to start tracking hook lineage.",),
    )?;
    module.getattr("HookLineage")?.call0()
}

#[pyfunction(pass_module, name = "get_hook_lineage_collector")]
fn select_collector<'py>(module: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyAny>> {
    let readers = module
        .py()
        .import("airflow.sdk.plugins_manager")?
        .getattr("get_hook_lineage_readers_plugins")?
        .call0()?;
    let class = if readers.is_truthy()? {
        "HookLineageCollector"
    } else {
        "NoOpCollector"
    };
    module.getattr(class)?.call0()
}

fn init_base(
    module: &Bound<'_, PyModule>,
    class: &str,
    instance: &Bound<'_, PyAny>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    module
        .py()
        .import("builtins")?
        .getattr("super")?
        .call1((module.getattr(class)?, instance))?
        .call_method("__init__", (), kwargs)?;
    Ok(())
}

#[pyfunction(pass_module, signature = (instance, /, **kwargs), text_signature = "(self, **kwargs)")]
fn collector_init(
    module: &Bound<'_, PyModule>,
    instance: &Bound<'_, PyAny>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    init_base(module, "HookLineageCollector", instance, kwargs)?;
    initialize(instance)
}

#[pyfunction(pass_module, signature = (instance, /, **kwargs), text_signature = "(self, **kwargs)")]
fn reader_init(
    module: &Bound<'_, PyModule>,
    instance: &Bound<'_, PyAny>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    init_base(module, "HookLineageReader", instance, kwargs)?;
    instance.setattr(
        "lineage_collector",
        module.getattr("get_hook_lineage_collector")?.call0()?,
    )
}

/// Return the current lineage snapshot.
#[pyfunction(text_signature = "(self)")]
fn retrieve_hook_lineage<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    instance
        .getattr("lineage_collector")?
        .getattr("collected_assets")
}

type Annotations<'a> = &'a [(&'a str, &'a str)];

const ASSET_OPTIONS: [(&str, &str); 6] = [
    ("scheme", "str | None"),
    ("uri", "str | None"),
    ("name", "str | None"),
    ("group", "str | None"),
    ("asset_kwargs", "dict | None"),
    ("asset_extra", "dict[str, JsonValue] | None"),
];

/// Create an asset by URI or name, or use the provider factory for a scheme.
#[pyfunction(signature = (collector, *, scheme=None, uri=None, name=None, group=None, asset_kwargs=None, asset_extra=None),
    text_signature = "(self, *, scheme=None, uri=None, name=None, group=None, asset_kwargs=None, asset_extra=None)")]
fn create_asset<'py>(
    collector: &Bound<'py, PyAny>,
    scheme: Option<&Bound<'py, PyAny>>,
    uri: Option<&Bound<'py, PyAny>>,
    name: Option<&Bound<'py, PyAny>>,
    group: Option<&Bound<'py, PyAny>>,
    asset_kwargs: Option<&Bound<'py, PyAny>>,
    asset_extra: Option<&Bound<'py, PyAny>>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let none = collector.py().None().into_bound(collector.py());
    let [scheme, uri, name, group, asset_kwargs, asset_extra] =
        [scheme, uri, name, group, asset_kwargs, asset_extra].map(|value| value.unwrap_or(&none));
    create_asset_impl(
        collector,
        scheme,
        uri,
        name,
        group,
        asset_kwargs,
        asset_extra,
    )
}

macro_rules! asset_method {
    ($name:ident, $input:literal, $doc:literal) => {
        #[doc = $doc]
        #[pyfunction(pass_module, signature = (collector, context, scheme=None, uri=None, name=None, group=None, asset_kwargs=None, asset_extra=None),
            text_signature = "(self, context, scheme=None, uri=None, name=None, group=None, asset_kwargs=None, asset_extra=None)")]
        fn $name<'py>(
            module: &Bound<'py, PyModule>,
            collector: &Bound<'py, PyAny>,
            context: &Bound<'py, PyAny>,
            scheme: Option<&Bound<'py, PyAny>>,
            uri: Option<&Bound<'py, PyAny>>,
            name: Option<&Bound<'py, PyAny>>,
            group: Option<&Bound<'py, PyAny>>,
            asset_kwargs: Option<&Bound<'py, PyAny>>,
            asset_extra: Option<&Bound<'py, PyAny>>,
        ) -> PyResult<()> {
            let py = module.py();
            let none = py.None().into_bound(py);
            let options = PyDict::new(py);
            let values = [scheme, uri, name, group, asset_kwargs, asset_extra];
            for ((name, _), value) in ASSET_OPTIONS.into_iter().zip(values) {
                options.set_item(name, value.unwrap_or(&none))?;
            }
            add_asset(module, collector, $input, context, &options)
        }
    };
}

asset_method!(
    add_input_asset,
    true,
    "Record an input asset in the supplied context."
);
asset_method!(
    add_output_asset,
    false,
    "Record an output asset in the supplied context."
);

#[pyfunction(signature = (_collector, /, *_args, **_kwargs), text_signature = "(self, *_, **__)")]
fn ignore_lineage(
    _collector: &Bound<'_, PyAny>,
    _args: &Bound<'_, PyTuple>,
    _kwargs: Option<&Bound<'_, PyDict>>,
) {
}

fn namespace<'py>(py: Python<'py>, doc: &str) -> PyResult<Bound<'py, PyDict>> {
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__doc__", doc)?;
    Ok(namespace)
}

fn register_record(
    module: &Bound<'_, PyModule>,
    name: &str,
    doc: &str,
    fields: Annotations<'_>,
    list_defaults: bool,
) -> PyResult<()> {
    let py = module.py();
    let attrs = py.import("attrs")?;
    let namespace = namespace(py, doc)?;
    namespace.set_item("__annotations__", fields.iter().copied().into_py_dict(py)?)?;
    if list_defaults {
        let factory = [("factory", py.get_type::<PyList>())].into_py_dict(py)?;
        for (field, _) in fields {
            namespace.set_item(field, attrs.call_method("field", (), Some(&factory))?)?;
        }
    }
    let class = py
        .get_type::<PyType>()
        .call1((name, PyTuple::empty(py), namespace))?;
    module.add(name, attrs.call_method1("define", (class,))?)
}

fn method<'py>(
    function: Bound<'py, PyCFunction>,
    class: &str,
    name: &str,
    annotations: Annotations<'_>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = function.py();
    let signature = py
        .import("inspect")?
        .call_method1("signature", (&function,))?;
    let fields = annotations.iter().copied().into_py_dict(py)?;
    let updated = PyList::empty(py);
    for parameter in signature
        .getattr("parameters")?
        .call_method0("values")?
        .try_iter()?
    {
        let parameter = parameter?;
        let parameter = if let Some(annotation) = fields.get_item(parameter.getattr("name")?)? {
            let options = [("annotation", annotation)].into_py_dict(py)?;
            parameter.call_method("replace", (), Some(&options))?
        } else {
            parameter
        };
        updated.append(parameter)?;
    }
    let options = [("parameters", updated)].into_py_dict(py)?;
    if let Some(annotation) = fields.get_item("return")? {
        options.set_item("return_annotation", annotation)?;
    }
    let signature = signature.call_method("replace", (), Some(&options))?;
    let doc = function.getattr("__doc__")?;
    let method = native_method(&signature, Some(function.into_any()))?;
    method.setattr("__module__", MODULE_PATH)?;
    method.setattr("__name__", name)?;
    method.setattr("__qualname__", format!("{class}.{name}"))?;
    method.setattr("__doc__", doc)?;
    method.setattr("__annotations__", fields)?;
    Ok(method)
}

fn register_collectors(
    module: &Bound<'_, PyModule>,
    logging_mixin: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let py = module.py();
    let property = py.import("builtins")?.getattr("property")?;
    let class = "HookLineageCollector";
    let collector = namespace(py, "Collect asset and metadata lineage from hooks.")?;
    let mut create_annotations = ASSET_OPTIONS.to_vec();
    create_annotations.push(("return", "Asset | None"));
    let mut add_annotations = vec![("context", "LineageContext")];
    add_annotations.extend(ASSET_OPTIONS);
    for (name, function, annotations) in [
        (
            "__init__",
            wrap_pyfunction!(collector_init, module)?,
            &[][..],
        ),
        (
            "create_asset",
            wrap_pyfunction!(create_asset, module)?,
            &create_annotations,
        ),
        (
            "add_input_asset",
            wrap_pyfunction!(add_input_asset, module)?,
            &add_annotations,
        ),
        (
            "add_output_asset",
            wrap_pyfunction!(add_output_asset, module)?,
            &add_annotations,
        ),
        (
            "add_extra",
            wrap_pyfunction!(add_extra, module)?,
            &[
                ("context", "LineageContext"),
                ("key", "str"),
                ("value", "Any"),
            ],
        ),
    ] {
        collector.set_item(name, method(function, class, name, annotations)?)?;
    }
    for (name, function, annotation) in [
        (
            "collected_assets",
            wrap_pyfunction!(snapshot, module)?,
            "HookLineage",
        ),
        (
            "has_collected",
            wrap_pyfunction!(has_collected, module)?,
            "bool",
        ),
    ] {
        let getter = method(function, class, name, &[("return", annotation)])?;
        collector.set_item(name, property.call1((getter,))?)?;
    }
    let collector = py
        .get_type::<PyType>()
        .call1((class, (logging_mixin,), collector))?;
    module.add(class, &collector)?;

    let class = "NoOpCollector";
    let noop = namespace(py, "Discard lineage when no reader is registered.")?;
    let ignore = wrap_pyfunction!(ignore_lineage, module)?;
    for name in ["add_input_asset", "add_output_asset", "add_extra"] {
        noop.set_item(name, method(ignore.clone(), class, name, &[])?)?;
    }
    let getter = method(
        wrap_pyfunction!(disabled_snapshot, module)?,
        class,
        "collected_assets",
        &[("return", "HookLineage")],
    )?;
    noop.set_item("collected_assets", property.call1((getter,))?)?;
    module.add(
        class,
        py.get_type::<PyType>().call1((class, (collector,), noop))?,
    )
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.add_function(wrap_pyfunction!(__getattr__, module)?)?;
    register_record(
        module,
        "AssetLineageInfo",
        "An asset, its occurrence count, and the context that reported it.",
        &[
            ("asset", "Asset"),
            ("count", "int"),
            ("context", "LineageContext"),
        ],
        false,
    )?;
    register_record(
        module,
        "ExtraLineageInfo",
        "A metadata entry, its occurrence count, and the context that reported it.",
        &[
            ("key", "str"),
            ("value", "Any"),
            ("count", "int"),
            ("context", "LineageContext"),
        ],
        false,
    )?;
    register_record(
        module,
        "HookLineage",
        "A snapshot of collected inputs, outputs, and additional metadata.",
        &[
            ("inputs", "list[AssetLineageInfo]"),
            ("outputs", "list[AssetLineageInfo]"),
            ("extra", "list[ExtraLineageInfo]"),
        ],
        true,
    )?;

    let logging_mixin = crate::compat::logging::sdk_base(py)?;
    register_collectors(module, &logging_mixin)?;
    let class = "HookLineageReader";
    let reader = namespace(py, "Read lineage from the shared hook collector.")?;
    for (name, function, annotations) in [
        ("__init__", wrap_pyfunction!(reader_init, module)?, &[][..]),
        (
            "retrieve_hook_lineage",
            wrap_pyfunction!(retrieve_hook_lineage, module)?,
            &[("return", "HookLineage")][..],
        ),
    ] {
        reader.set_item(name, method(function, class, name, annotations)?)?;
    }
    module.add(
        class,
        py.get_type::<PyType>()
            .call1((class, (logging_mixin,), reader))?,
    )?;
    module.add(
        "get_hook_lineage_collector",
        py.import("functools")?
            .call_method1("cache", (wrap_pyfunction!(select_collector, module)?,))?,
    )?;
    module.add(
        "__all__",
        vec![
            "AssetLineageInfo",
            "ExtraLineageInfo",
            "HookLineage",
            "HookLineageCollector",
            "HookLineageReader",
            "MAX_COLLECTED_ASSETS",
            "MAX_COLLECTED_EXTRA",
            "NoOpCollector",
            "get_hook_lineage_collector",
        ],
    )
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

pub const LEGACY_PATH: &str = "airflow.lineage";

const HOOK_PATH: &str = "airflow.lineage.hook";
static LEGACY_MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction(name = "__getattr__", pass_module)]
fn legacy_attr<'py>(module: &Bound<'py, PyModule>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    if module.name()? == LEGACY_PATH {
        if name != "hook" {
            return Err(pyo3::exceptions::PyAttributeError::new_err(name.to_owned()));
        }
        crate::compat::objects::warn_redirect(py, LEGACY_PATH, name, MODULE_PATH)?;
        return Ok(py.import(MODULE_PATH)?.into_any());
    }
    if name.starts_with("__") && name.ends_with("__") {
        return Err(pyo3::exceptions::PyAttributeError::new_err(name.to_owned()));
    }
    crate::compat::objects::warn_redirect(py, HOOK_PATH, name, &format!("{MODULE_PATH}.{name}"))?;
    py.import(MODULE_PATH)?.getattr(name)
}

#[pyfunction(name = "_riir_exec_module")]
fn legacy_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.add_function(wrap_pyfunction!(legacy_attr, module)?)?;
    let hook = PyModule::new(py, HOOK_PATH)?;
    hook.add_function(wrap_pyfunction!(legacy_attr, &hook)?)?;
    py.import("sys")?
        .getattr("modules")?
        .call_method1("setdefault", (HOOK_PATH, hook))?;
    Ok(())
}

pub fn legacy_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(LEGACY_MODULE
        .get_or_try_init(py, || {
            let module = PyModule::new(py, LEGACY_PATH)?;
            module.add_function(wrap_pyfunction!(legacy_exec_module, &module)?)?;
            Ok::<_, PyErr>(module.unbind())
        })?
        .bind(py)
        .clone())
}

#[pyfunction(pass_module)]
fn __getattr__<'py>(module: &Bound<'py, PyModule>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let value = match name {
        "MAX_COLLECTED_ASSETS" | "MAX_COLLECTED_EXTRA" => {
            let (option, default) = if name == "MAX_COLLECTED_ASSETS" {
                ("max_assets_per_collector", 100)
            } else {
                ("max_extras_per_collector", 200)
            };
            let conf = py.import("airflow.sdk.configuration")?.getattr("conf")?;
            let kwargs = [("fallback", default)].into_py_dict(py)?;
            conf.call_method("getint", ("lineage", option), Some(&kwargs))?
        }
        _ => return Err(pyo3::exceptions::PyAttributeError::new_err(name.to_owned())),
    };
    module.setattr(name, &value)?;
    Ok(value)
}
