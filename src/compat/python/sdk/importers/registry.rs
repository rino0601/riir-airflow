use super::*;

pub(super) fn config_error(py: Python<'_>, msg: String) -> PyErr {
    match py
        .import("airflow.sdk.exceptions")
        .and_then(|m| m.call_method1("AirflowConfigException", (msg,)))
    {
        Ok(e) => PyErr::from_value(e),
        Err(e) => e,
    }
}

pub(super) struct Spec<'py> {
    path: Obj<'py>,
    kwargs: Bound<'py, PyDict>,
    pub extensions: Option<Vec<String>>,
    context: String,
}
pub(super) fn specs<'py>(configs: &Obj<'py>, context: &str) -> PyResult<Vec<Spec<'py>>> {
    let py = configs.py();
    if !configs.is_instance_of::<PyList>() {
        return Err(config_error(
            py,
            format!("Invalid importer configuration for {context}: expected a list of entries."),
        ));
    }
    let mut out = vec![];
    for item in configs.try_iter()? {
        let item = item?;
        let entry = if item.is_instance_of::<PyString>() {
            let d = PyDict::new(py);
            d.set_item("classpath", item)?;
            d
        } else {
            item.cast_into::<PyDict>().map_err(|_| {
                config_error(py, format!("Invalid importer configuration for {context}: each entry must be a dictionary or a classpath string."))
            })?
        };
        let path = entry.call_method1("get", ("classpath",))?;
        if !path.is_truthy()? {
            return Err(config_error(
                py,
                format!("Missing required 'classpath' in importer configuration for {context}."),
            ));
        }
        let kwargs = entry
            .call_method1("get", ("kwargs", PyDict::new(py)))?
            .cast_into::<PyDict>()
            .map_err(|_| {
            config_error(py, format!("Field 'kwargs' must be a dictionary in importer configuration for {context}."))
        })?;
        let exts = entry.call_method1("get", ("extensions",))?;
        let extensions = if exts.is_none() {
            None
        } else {
            if !exts.is_instance_of::<PyList>() || exts.extract::<Vec<String>>().is_err() {
                return Err(config_error(
                    py,
                    format!(
                        "Field 'extensions' must be a list of strings in importer configuration for {context}."
                    ),
                ));
            }
            Some(_normalize_extensions(&exts)?)
        };
        out.push(Spec {
            path,
            kwargs,
            extensions,
            context: context.into(),
        });
    }
    Ok(out)
}

impl<'py> Spec<'py> {
    pub fn build(&self) -> PyResult<Obj<'py>> {
        let py = self.path.py();
        let importer = py
            .import("airflow.sdk._shared.module_loading")?
            .call_method1("import_string", (&self.path,))
            .and_then(|cls| cls.call((), Some(&self.kwargs)))
            .map_err(|e| {
                if !e.is_instance_of::<PyException>(py) {
                    return e;
                }
                let err = config_error(
                    py,
                    format!(
                        "Failed to load DAG importer '{}' for {}: {}",
                        self.path,
                        self.context,
                        e.value(py)
                    ),
                );
                err.set_cause(py, Some(e));
                err
            })?;
        if !importer.is_instance(&base(py, "AbstractDagImporter")?)? {
            let t = importer.get_type();
            return Err(config_error(
                py,
                format!(
                    "Configured DAG importer {}.{} for {} must inherit from AbstractDagImporter.",
                    t.getattr("__module__")?,
                    t.getattr("__qualname__")?,
                    self.context
                ),
            ));
        }
        if let Some(exts) = &self.extensions {
            set_extensions(&importer, exts)?;
        }
        Ok(importer)
    }
}

fn set_extensions(importer: &Obj<'_>, exts: &[String]) -> PyResult<()> {
    let py = importer.py();
    if importer.hasattr("supported_extensions")?
        && let Err(e) = importer.setattr("supported_extensions", exts.to_vec())
        && !e.is_instance_of::<PyAttributeError>(py)
        && !e.is_instance_of::<PyTypeError>(py)
    {
        return Err(e);
    }
    Ok(())
}

// Routes are either live importers or deferred specs shared across extensions.
#[pyclass]
struct Pending {
    path: Py<PyAny>,
    kwargs: Py<PyDict>,
    extensions: Vec<String>,
    context: String,
}
#[pyfunction(signature=(slf,register_defaults=true))]
fn __init__(slf: &Obj<'_>, register_defaults: bool) -> PyResult<()> {
    let py = slf.py();
    slf.setattr("_routes", PyDict::new(py))?;
    slf.setattr("_ordered", PyList::empty(py))?;
    slf.setattr("coordinator_importer_error", py.None())?;
    if register_defaults {
        for (path, name) in [(PYTHON, "PythonDagImporter"), (ZIP, "ZipImporter")] {
            slf.call_method1("register", (py.import(path)?.getattr(name)?.call0()?,))?;
        }
    }
    Ok(())
}

fn install_route(slf: &Obj<'_>, ext: &str, owner: &Obj<'_>) -> PyResult<()> {
    let routes = slf.getattr("_routes")?;
    let ordered = slf.getattr("_ordered")?;
    let old = routes.call_method1("get", (ext,))?;
    routes.set_item(ext, owner)?;
    if !old.is_none() {
        let label = |o: &Obj<'_>| -> PyResult<String> {
            if let Ok(p) = o.extract::<PyRef<Pending>>() {
                Ok(p.path.bind(o.py()).to_string())
            } else {
                Ok(o.get_type().name()?.to_string())
            }
        };
        slf.py()
            .import("logging")?
            .call_method1("getLogger", (BASE,))?
            .call_method1(
                "warning",
                (
                    "Extension '%s' already registered by %s, overriding with %s",
                    ext,
                    label(&old)?,
                    label(owner)?,
                ),
            )?;
        if ordered.contains(&old)? && !routes.call_method0("values")?.contains(&old)? {
            ordered.call_method1("remove", (old,))?;
        }
    }
    Ok(())
}
fn remember(slf: &Obj<'_>, importer: &Obj<'_>) -> PyResult<()> {
    let ordered = slf.getattr("_ordered")?;
    if !ordered.contains(importer)? {
        ordered.call_method1("append", (importer,))?;
    }
    Ok(())
}

#[pyfunction(signature=(slf,importer,extensions=None))]
fn register(slf: &Obj<'_>, importer: &Obj<'_>, extensions: Option<&Obj<'_>>) -> PyResult<()> {
    let exts = match extensions {
        Some(e) => _normalize_extensions(e)?,
        None => {
            let e = slf.py().import("builtins")?.call_method1(
                "getattr",
                (importer, "supported_extensions", slf.py().None()),
            )?;
            if e.is_none() {
                vec![]
            } else if e.is_callable() {
                _normalize_extensions(&e.call0()?)?
            } else {
                _normalize_extensions(&e)?
            }
        }
    };
    if !exts.is_empty() {
        set_extensions(importer, &exts)?;
    }
    for ext in exts {
        install_route(slf, &ext, importer)?;
    }
    remember(slf, importer)
}

#[pyfunction]
fn register_specs(slf: &Obj<'_>, configs: &Obj<'_>, context: &str) -> PyResult<()> {
    for spec in specs(configs, context)? {
        if let Some(extensions) = spec.extensions {
            let p = Bound::new(
                slf.py(),
                Pending {
                    path: spec.path.unbind(),
                    kwargs: spec.kwargs.unbind(),
                    context: spec.context,
                    extensions: extensions.clone(),
                },
            )?;
            for ext in extensions {
                install_route(slf, &ext, &p)?;
            }
        } else {
            slf.call_method1("register", (spec.build()?,))?;
        }
    }
    Ok(())
}

fn resolve<'py>(slf: &Obj<'py>, route: Obj<'py>) -> PyResult<Obj<'py>> {
    let py = slf.py();
    let Ok(p) = route.extract::<PyRef<Pending>>() else {
        return Ok(route);
    };
    let spec = Spec {
        path: p.path.bind(py).clone(),
        kwargs: p.kwargs.bind(py).clone(),
        context: p.context.clone(),
        extensions: Some(p.extensions.clone()),
    };
    let importer = spec.build()?;
    let routes = slf.getattr("_routes")?;
    for ext in &p.extensions {
        if routes.get_item(ext)?.is(&route) {
            routes.set_item(ext, &importer)?;
        }
    }
    remember(slf, &importer)?;
    Ok(importer)
}
#[pyfunction]
fn warm_importers(slf: &Obj<'_>) -> PyResult<()> {
    for route in slf.getattr("_routes")?.call_method0("values")?.try_iter()? {
        resolve(slf, route?)?;
    }
    Ok(())
}
#[pyfunction]
fn supported_extensions<'py>(slf: &Obj<'py>) -> PyResult<Obj<'py>> {
    slf.py()
        .import("builtins")?
        .call_method1("sorted", (slf.getattr("_routes")?,))
}
fn lookup<'py>(slf: &Obj<'py>, definition: &Obj<'py>) -> PyResult<Obj<'py>> {
    let route = slf
        .getattr("_routes")?
        .call_method1("get", (get_file_suffix(definition)?,))?;
    if !route.is_none() {
        return Ok(route);
    }
    for i in slf
        .getattr("_ordered")?
        .call_method0("__reversed__")?
        .try_iter()?
    {
        let i = i?;
        if i.call_method1("can_handle", (definition,))?.is_truthy()? {
            return Ok(i);
        }
    }
    Ok(route)
}
#[pyfunction]
fn get_importer<'py>(slf: &Obj<'py>, definition: &Obj<'py>) -> PyResult<Obj<'py>> {
    resolve(slf, lookup(slf, definition)?)
}
#[pyfunction]
fn can_handle(slf: &Obj<'_>, definition: &Obj<'_>) -> PyResult<bool> {
    Ok(!lookup(slf, definition)?.is_none())
}

#[pyfunction(signature=(slf,bundle,*,safe_mode=true))]
fn list_dag_definitions<'py>(
    slf: &Obj<'py>,
    bundle: &Obj<'py>,
    safe_mode: bool,
) -> PyResult<Obj<'py>> {
    warm_importers(slf)?;
    let py = slf.py();
    // A provider may yield definitions as it discovers them. Do not exhaust
    // it (or start the next importer) before handing each item to DagBag.
    let list = py.import("functools")?.call_method1(
        "partial",
        (wrap_pyfunction!(list_from, py)?, slf, bundle, safe_mode),
    )?;
    let listings = py
        .import("builtins")?
        .call_method1("map", (list, slf.getattr("_ordered")?))?;
    py.import("itertools")?
        .getattr("chain")?
        .call_method1("from_iterable", (listings,))
}

#[pyfunction]
fn list_from<'py>(
    registry: &Obj<'py>,
    bundle: &Obj<'py>,
    safe_mode: bool,
    importer: &Obj<'py>,
) -> PyResult<Obj<'py>> {
    let py = registry.py();
    let kw = PyDict::new(py);
    kw.set_item("safe_mode", safe_mode)?;
    let items = importer.call_method("list_dag_definitions", (bundle,), Some(&kw))?;
    let pair = py.import("functools")?.call_method1(
        "partial",
        (
            wrap_pyfunction!(pair_definition, py)?,
            registry.getattr("_routes")?,
            importer,
        ),
    )?;
    let builtins = py.import("builtins")?;
    let pairs = builtins.call_method1("map", (pair, items))?;
    builtins.call_method1("filter", (py.None(), pairs))
}

#[pyfunction]
fn pair_definition<'py>(
    routes: &Obj<'py>,
    importer: &Obj<'py>,
    item: &Obj<'py>,
) -> PyResult<Option<(Obj<'py>, Obj<'py>)>> {
    if item.is_instance(&base(item.py(), "FilesystemDagDefinition")?)?
        && !routes
            .call_method1("get", (item.getattr("suffix")?, importer))?
            .is(importer)
    {
        return Ok(None);
    }
    Ok(Some((importer.clone(), item.clone())))
}
fn manager(py: Python<'_>) -> PyResult<Obj<'_>> {
    py.import("airflow.sdk.execution_time.coordinator")?
        .getattr("get_coordinator_manager")
}
#[pyfunction(signature=(cls,bundle_name=None))]
fn from_config<'py>(cls: &Obj<'py>, bundle_name: Option<&str>) -> PyResult<Obj<'py>> {
    let py = cls.py();
    let registry = cls.call0()?;
    let bundle_name = bundle_name.filter(|s| !s.is_empty());
    if let Some(name) = bundle_name {
        let build = py
            .import("airflow.sdk.coordinators._dag_importer")?
            .getattr("build_coordinator_dag_importers")?;
        match manager(py)?.call0() {
            Ok(m) => match build.call1((m, name)) {
                Ok(importers) => {
                    for i in importers.try_iter()? {
                        registry.call_method1("register", (i?,))?;
                    }
                }
                Err(e) if e.is_instance_of::<PyException>(py) => {
                    registry.setattr("coordinator_importer_error", e.value(py))?
                }
                Err(e) => return Err(e),
            },
            Err(e) if e.is_instance_of::<PyException>(py) => {
                py.import("logging")?.call_method1(
                    "warning",
                    ("Cannot load coordinators for %s: %s", name, e.value(py)),
                )?;
            }
            Err(e) => return Err(e),
        }
    }
    let kw = PyDict::new(py);
    kw.set_item("fallback", py.None())?;
    let config = |key: &str| conf(py)?.call_method("getjson", ("dag_processor", key), Some(&kw));
    let global = config("dag_importer_configs")?;
    if global.is_truthy()? {
        if !global.is_instance_of::<PyList>() {
            return Err(config_error(
                py,
                format!(
                    "Section `dag_processor` key `dag_importer_configs` must be a list but got {}",
                    global.get_type().name()?
                ),
            ));
        }
        registry.call_method1("register_specs", (global, "global configuration"))?;
    }
    if let Some(name) = bundle_name
        && let Ok(bundles) = config("dag_bundle_config_list")?.cast_into::<PyList>()
    {
        for item in bundles.iter() {
            if item.is_instance_of::<PyDict>() && item.call_method1("get", ("name",))?.eq(name)? {
                let configs = item.call_method1("get", ("importers",))?;
                if configs.is_truthy()? {
                    registry
                        .call_method1("register_specs", (configs, format!("bundle '{name}'")))?;
                }
                break;
            }
        }
    }
    Ok(registry)
}
#[pyfunction(signature=(bundle_name=None))]
fn get_importer_registry<'py>(py: Python<'py>, bundle_name: Option<&str>) -> PyResult<Obj<'py>> {
    base(py, "DagImporterRegistry")?.call_method1("from_config", (bundle_name,))
}
#[pyfunction]
fn reset_importer_registry(py: Python<'_>) -> PyResult<()> {
    base(py, "get_importer_registry")?.call_method0("cache_clear")?;
    manager(py)?.call_method0("cache_clear")?;
    Ok(())
}
pub(super) fn install(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let ns = methods!(
        m,
        __init__,
        register,
        register_specs,
        warm_importers,
        supported_extensions,
        get_importer,
        can_handle,
        list_dag_definitions
    );
    let builtins = py.import("builtins")?;
    ns.set_item(
        "from_config",
        builtins.call_method1("classmethod", (wrap_pyfunction!(from_config, m)?,))?,
    )?;
    ns.set_item(
        "reset",
        builtins.call_method1(
            "staticmethod",
            (wrap_pyfunction!(reset_importer_registry, m)?,),
        )?,
    )?;
    class(m, "DagImporterRegistry", builtins.getattr("object")?, &ns)?;
    m.add(
        "get_importer_registry",
        py.import("functools")?
            .call_method1("cache", (wrap_pyfunction!(get_importer_registry, m)?,))?,
    )?;
    m.add_function(wrap_pyfunction!(reset_importer_registry, m)?)
}
