use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList};

pub const MODULE_PATH: &str = "airflow.sdk.lineage";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction]
fn _initialize(collector: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = collector.py();
    // Provider common.compat checks for _extra before applying its legacy polyfill.
    for name in ["_inputs", "_outputs", "_extra"] {
        collector.setattr(name, PyDict::new(py))?;
    }
    collector.setattr(
        "_asset_factories",
        py.import("airflow.sdk.providers_manager_runtime")?
            .getattr("ProvidersManagerTaskRuntime")?
            .call0()?
            .getattr("asset_factories")?,
    )
}

#[pyfunction(pass_module)]
fn _create_asset<'py>(
    module: &Bound<'py, PyModule>,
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
    let result = module
        .getattr("_call_factory")?
        .call1((factory, asset_kwargs, asset_extra));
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

#[pyfunction(pass_module)]
fn _add_asset<'py>(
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

#[pyfunction(pass_module)]
fn _add_extra<'py>(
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

#[pyfunction(pass_module)]
fn _snapshot<'py>(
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

#[pyfunction]
fn _has_collected(collector: &Bound<'_, PyAny>) -> PyResult<bool> {
    for attribute in ["_inputs", "_outputs", "_extra"] {
        if collector.getattr(attribute)?.is_truthy()? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[pyfunction(pass_module)]
fn _disabled_snapshot<'py>(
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
fn _select_collector<'py>(module: &Bound<'py, PyModule>) -> PyResult<Bound<'py, PyAny>> {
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

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    for function in [
        wrap_pyfunction!(_initialize, module)?,
        wrap_pyfunction!(_create_asset, module)?,
        wrap_pyfunction!(_add_asset, module)?,
        wrap_pyfunction!(_add_extra, module)?,
        wrap_pyfunction!(_snapshot, module)?,
        wrap_pyfunction!(_has_collected, module)?,
        wrap_pyfunction!(_disabled_snapshot, module)?,
    ] {
        module.add_function(function)?;
    }
    module.setattr(
        "_select_collector",
        wrap_pyfunction!(_select_collector, module)?,
    )?;
    module.py().run(
        &std::ffi::CString::new(include_str!("lineage/declarations.py"))
            .expect("lineage declarations contain no NUL"),
        Some(&module.dict()),
        None,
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
