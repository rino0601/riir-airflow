use crate::local_dags::{LocalDags, discovery_scope};
use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use std::path::PathBuf;

type Obj<'py> = Bound<'py, PyAny>;

fn record(scan: &mut LocalDags, bundle: &Obj<'_>, error: &Obj<'_>) -> PyResult<()> {
    scan.import_error(
        &bundle.getattr("path")?.extract::<PathBuf>()?,
        &error.getattr("source_reference")?.extract::<String>()?,
        error.getattr("stacktrace")?.extract()?,
        error.getattr("message")?.extract()?,
    );
    Ok(())
}

fn policies(dag: &Obj<'_>) -> PyResult<()> {
    let py = dag.py();
    let hook = super::python::policies::collection_hooks(py)?;
    let args = PyDict::new(py);
    args.set_item("dag", dag)?;
    hook.call_method("dag_policy", (), Some(&args))?;
    args.clear();
    for task in dag.getattr("tasks")?.try_iter()? {
        let task = task?;
        if task.hasattr("end_from_trigger")?
            && task.getattr("end_from_trigger")?.is_truthy()?
            && py
                .import("airflow.listeners.listener")?
                .call_method0("get_listener_manager")?
                .getattr("has_listeners")?
                .is_truthy()?
        {
            return Err(PyErr::from_value(py.import("airflow.exceptions")?.getattr("AirflowException")?.call1((
                "Listeners are not supported with end_from_trigger=True for deferrable operators. Task %s in DAG %s has end_from_trigger=True with listeners from plugins. Set end_from_trigger=False to use listeners.",
                task.getattr("task_id")?, dag.getattr("dag_id")?,
            ))?));
        }
        args.set_item("task", task)?;
        hook.call_method("task_policy", (), Some(&args))?;
    }
    Ok(())
}

struct BundleResults<'py> {
    name: String,
    root: PathBuf,
    team: Option<String>,
    dags: Bound<'py, PyDict>,
    sources: Bound<'py, PyDict>,
    warnings: Bound<'py, PyDict>,
    cycles: Bound<'py, PyDict>,
}

fn check_bundle_dag<'py>(dag: &Obj<'py>) -> PyResult<Obj<'py>> {
    let py = dag.py();
    let warnings = py.import("warnings")?;
    let category = py
        .import("airflow.sdk.exceptions")?
        .getattr("TaskGroupCycleDeprecationWarning")?;
    let options = PyDict::new(py);
    options.set_item("record", true)?;
    let capture = warnings.call_method("catch_warnings", (), Some(&options))?;
    let records = super::python::sdk::importers::within(&capture, |records| {
        warnings.call_method1("simplefilter", ("always", &category))?;
        dag.call_method0("check_cycle")?;
        Ok(records)
    })?;
    let mut cycle = py.None().into_bound(py);
    for record in records.try_iter()? {
        let record = record?;
        let message = record.getattr("message")?;
        let kind = record.getattr("category")?;
        if kind.cast::<pyo3::types::PyType>()?.is_subclass(&category)? {
            cycle = message.str()?.into_any();
        }
        options.clear();
        options.set_item("source", record.getattr("source")?)?;
        warnings.call_method(
            "warn_explicit",
            (
                message,
                kind,
                record.getattr("filename")?,
                record.getattr("lineno")?,
            ),
            Some(&options),
        )?;
    }
    Ok(cycle)
}

fn validate<'py>(
    dag: &Obj<'py>,
    path: &str,
    output: Option<&BundleResults<'py>>,
) -> PyResult<Obj<'py>> {
    let py = dag.py();
    dag.setattr("fileloc", path)?;
    let exceptions = py.import("airflow.exceptions")?;
    let file = std::path::Path::new(path);
    let relative = output
        .and_then(|out| file.strip_prefix(&out.root).ok())
        .unwrap_or(file);
    dag.setattr("relative_fileloc", relative.to_string_lossy())?;
    dag.setattr("bundle_name", output.map(|out| &out.name))?;
    dag.call_method0("validate")?;
    let team = output.and_then(|out| out.team.as_deref());
    for task in dag.getattr("tasks")?.try_iter()? {
        let task = task?;
        let name = task.getattr("executor")?;
        if !name.is_truthy()? {
            continue;
        }
        let loader = py
            .import("airflow.executors.executor_loader")?
            .getattr("ExecutorLoader")?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("validate_teams", false)?;
        for owner in team.map(Some).into_iter().chain([None]) {
            kwargs.set_item("team_name", owner)?;
            match loader.call_method("lookup_executor_name_by_str", (&name,), Some(&kwargs)) {
                Ok(_) => break,
                Err(err) => {
                    let unknown = exceptions.getattr("UnknownExecutorException")?;
                    if !err.value(py).is_instance(&unknown)? {
                        return Err(err);
                    }
                    if owner.is_some() {
                        continue;
                    }
                    let id = task.getattr("task_id")?;
                    let reason = if let Some(team) = team {
                        let dag_id = dag.getattr("dag_id")?;
                        format!(
                            " for team '{team}' (the team associated with DAG '{dag_id}') or as a global executor. Make sure '{name}' is configured for team '{team}' or globally in your [core] executor configuration, or update the task's executor to use one of the configured executors for team '{team}' or available global executors."
                        )
                    } else {
                        ". Make sure it is listed in your [core] executor configuration, or update the task's executor to use one of the configured executors.".to_owned()
                    };
                    return Err(PyErr::from_value(unknown.call1((format!(
                        "Task '{id}' specifies executor '{name}', which is not available{reason}"
                    ),))?));
                }
            }
        }
    }
    let cycle = if output.is_some() {
        if let Some(pool) = team.and_then(crate::local_dags::team_pool) {
            for task in dag.getattr("tasks")?.try_iter()? {
                let task = task?;
                if task.getattr("pool")?.eq(crate::local_dags::DEFAULT_POOL)? {
                    task.setattr("pool", &pool)?;
                }
            }
        }
        check_bundle_dag(dag)?
    } else {
        dag.call_method0("check_cycle")?;
        py.None().into_bound(py)
    };
    dag.call_method0("resolve_template_files")?;
    dag.setattr(
        "last_loaded",
        py.import("pendulum")?.call_method1("now", ("UTC",))?,
    )?;
    if let Err(err) = policies(dag) {
        let value = err.value(py);
        if !err.is_instance_of::<PyException>(py)
            || value.is_instance(&exceptions.getattr("AirflowClusterPolicyViolation")?)?
            || value.is_instance(&exceptions.getattr("AirflowClusterPolicySkipDag")?)?
        {
            return Err(err);
        }
        return Err(PyErr::from_value(
            exceptions
                .getattr("AirflowClusterPolicyError")?
                .call1((value,))?,
        ));
    }
    Ok(cycle)
}

fn reject(scan: &mut LocalDags, path: &str, err: &PyErr, py: Python<'_>) -> PyResult<()> {
    scan.rejected(
        path,
        err.get_type(py).name()?.to_str()?,
        &err.value(py).to_string(),
    );
    Ok(())
}

fn import<'py>(
    output: Option<&BundleResults<'py>>,
    scan: &mut LocalDags,
    importer: &Obj<'_>,
    item: &Obj<'py>,
    bundle: &Obj<'_>,
    path: &str,
) -> PyResult<()> {
    let py = item.py();
    let token = item.getattr("freshness_token")?.extract::<String>()?;
    if !scan.needs_import(path, &token) {
        return Ok(());
    }
    if let Some(out) = output
        && out.warnings.contains(path)?
    {
        out.warnings.del_item(path)?;
        for (id, owner) in &scan.dags {
            if owner == path && out.sources.contains(id)? {
                out.sources.del_item(id)?;
            }
        }
    }
    let result = importer.call_method1("import_definition", (item, bundle))?;
    for error in result.getattr("errors")?.try_iter()? {
        record(scan, bundle, &error?)?;
    }
    if let Some(out) = output {
        out.warnings.set_item(path, result.getattr("warnings")?)?;
    }
    for warning in result.getattr("warnings")?.try_iter()? {
        let w = warning?;
        let line = w
            .getattr("line_number")?
            .extract::<Option<i64>>()?
            .unwrap_or_default();
        py.import("warnings")?.call_method1(
            "warn_explicit",
            (
                w.getattr("message")?,
                py.import("builtins")?.getattr("UserWarning")?,
                w.getattr("source_reference")?,
                line,
            ),
        )?;
    }
    let skip = py
        .import("airflow.exceptions")?
        .getattr("AirflowClusterPolicySkipDag")?;
    for dag in result.getattr("dags")?.try_iter()? {
        let dag = dag?;
        match validate(&dag, path, output) {
            Ok(cycle) => {
                let id = dag.getattr("dag_id")?.extract::<String>()?;
                if scan.accept(id.clone(), dag.getattr("fileloc")?.extract()?)
                    && let Some(out) = output
                {
                    out.dags.set_item(&id, dag)?;
                    out.cycles.set_item(&id, cycle)?;
                    match importer.call_method1("get_source_code", (item, &id)) {
                        Ok(source) => out.sources.set_item(id, source)?,
                        Err(err) if err.is_instance_of::<PyException>(py) => {
                            py.import("logging")?.call_method1(
                                "error",
                                (format!("Failed to read source code of {path}: {err}"),),
                            )?;
                        }
                        Err(err) => return Err(err),
                    }
                }
            }
            Err(err) if err.value(py).is_instance(&skip)? => continue,
            Err(err) if err.is_instance_of::<PyException>(py) => {
                reject(scan, path, &err, py)?;
            }
            Err(err) => return Err(err),
        }
    }
    scan.imported(path.to_owned(), token);
    Ok(())
}

fn dags_folder(py: Python<'_>) -> PyResult<PathBuf> {
    py.import("airflow.configuration")?
        .getattr("conf")?
        .call_method1("get_mandatory_value", ("core", "dags_folder"))?
        .extract()
}

pub(super) fn collect(py: Python<'_>) -> PyResult<LocalDags> {
    scan_folder(py, &dags_folder(py)?, None, None, None)
}

#[pyfunction(signature = (database, target))]
pub(crate) fn _prepare_local_bundle<'py>(
    py: Python<'py>,
    database: &str,
    target: Option<&str>,
) -> PyResult<Option<Bound<'py, PyDict>>> {
    let conf = py.import("airflow.configuration")?.getattr("conf")?;
    let Some(bundles) = configured_bundles(&conf, target.is_none())? else {
        if target.is_none() {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "DAG processor requires valid bundles with examples disabled",
            ));
        }
        return Ok(None);
    };
    let filename = ("logging", "log_filename_template");
    let log_id = ("elasticsearch", "log_id_template");
    let template = conf.call_method1("get", filename)?;
    let elasticsearch = conf.call_method1("get", log_id)?;
    let defaults = crate::sqlite::Defaults {
        slots: conf
            .call_method1("getint", ("core", "default_pool_task_slot_count"))?
            .extract()?,
        legacy_logs: template.eq(conf.call_method1("get_default_value", filename)?)?
            && elasticsearch.eq(conf.call_method1("get_default_value", log_id)?)?,
        filename: template.extract()?,
        elasticsearch_id: elasticsearch.extract()?,
    };
    let threshold = target
        .is_none()
        .then(|| {
            conf.call_method1("getint", ("dag_processor", "stale_dag_threshold"))?
                .extract::<i32>()
        })
        .transpose()?;
    let mut instances = std::collections::HashMap::new();
    for config in bundles.iter().filter(|b| !b.local()) {
        let class =
            super::objects::loader(py)?.call_method1("import_string", (&config.classpath,))?;
        let kwargs = py
            .import("json")?
            .call_method1(
                "loads",
                (serde_json::Value::Object(config.kwargs.clone()).to_string(),),
            )?
            .cast_into::<PyDict>()?;
        kwargs.set_item("name", &config.name)?;
        kwargs.set_item("version", py.None())?;
        let instance = class.call((), Some(&kwargs))?;
        if !instance.is_instance(
            &py.import("airflow.dag_processing.bundles.base")?
                .getattr("BaseDagBundle")?,
        )? {
            return Err(pyo3::exceptions::PyTypeError::new_err(format!(
                "{} must implement BaseDagBundle",
                config.classpath
            )));
        }
        instances.insert(config.name.clone(), instance);
    }
    let bundles = crate::dag_test::sync_bundles(database, &defaults, bundles, target)?;
    let default = dags_folder(py)?;
    let paths = py.import("sys")?.getattr("path")?;
    for bundle in bundles {
        let instance = instances.get(&bundle.name);
        let (root, version) = if let Some(instance) = instance {
            match refresh_external(instance) {
                Ok(result) => result,
                Err(e) if e.is_instance_of::<PyException>(py) => {
                    py.import("logging")?.call_method1(
                        "error",
                        ("Cannot refresh bundle %s: %s", &bundle.name, e.value(py)),
                    )?;
                    continue;
                }
                Err(e) => return Err(e),
            }
        } else {
            (bundle.root(&default), Default::default())
        };
        if !paths.contains(&root)? {
            paths.call_method1("append", (&root,))?;
        }
        let (scan, mut refresh) = collect_bundle(
            py,
            bundle.name.clone(),
            root,
            None,
            target.is_none(),
            instance,
        )?;
        refresh.version = version;
        scan.set_item("bundle", &bundle.name)?;
        if let Some(snapshots) = super::dag_snapshot::prepare(&scan, &conf)? {
            crate::dag_test::store_local_scan(database, &snapshots, &refresh, threshold)?;
            if let Some(target) = target
                && let Some(snapshot) = snapshots.iter().find(|s| s.id == target)
            {
                scan.set_item("stored", (&snapshot.hash, &snapshot.bundle))?;
            }
        } else if target.is_none() {
            return Err(pyo3::exceptions::PyValueError::new_err(format!(
                "Cannot serialize local bundle {}",
                bundle.name
            )));
        }
        if let Some(target) = target
            && scan.as_any().get_item("dags")?.contains(target)?
        {
            return Ok(Some(scan));
        }
    }
    let Some(target) = target else {
        return Ok(None);
    };
    Err(pyo3::exceptions::PyValueError::new_err(format!(
        "No configured bundle contains {target}"
    )))
}

fn refresh_external(instance: &Obj<'_>) -> PyResult<(PathBuf, crate::local_dags::BundleVersion)> {
    if !instance.getattr("is_initialized")?.is_truthy()? {
        instance.call_method0("initialize")?;
    }
    // Each one-shot processor sees this bundle for the first time, even
    // when another processor has already stored the current revision.
    let versioned = instance.getattr("supports_versioning")?.is_truthy()?;
    if versioned {
        instance.call_method0("get_current_version")?;
    }
    instance.call_method0("refresh")?;
    let mut revision = crate::local_dags::BundleVersion::default();
    if versioned {
        let result = instance.call_method0("get_current_version")?;
        let py = instance.py();
        if result.is_instance(
            &py.import("airflow.dag_processing.bundles.base")?
                .getattr("BundleVersion")?,
        )? {
            revision.version = result.getattr("version")?.extract()?;
            let data = result.getattr("data")?;
            if !data.is_none() {
                revision.data = Some(
                    py.import("json")?
                        .call_method1("dumps", (data,))?
                        .extract()?,
                );
            }
        } else {
            revision.version = result.extract()?;
        }
    }
    Ok((instance.getattr("path")?.extract()?, revision))
}

fn configured_bundles(
    conf: &Obj<'_>,
    processor: bool,
) -> PyResult<Option<Vec<crate::local_dags::BundleConfig>>> {
    if conf
        .call_method1("getboolean", ("core", "load_examples"))?
        .is_truthy()?
    {
        return Ok(None);
    }
    Ok(crate::local_dags::configured_bundles(
        &conf
            .call_method1("get", ("dag_processor", "dag_bundle_config_list"))?
            .extract::<String>()?,
        processor,
    ))
}

#[pyfunction]
pub(crate) fn _collect_bundle<'py>(
    py: Python<'py>,
    name: String,
    root: PathBuf,
    team: Option<String>,
) -> PyResult<Bound<'py, PyDict>> {
    let (data, _) = collect_bundle(py, name, root, team, false, None)?;
    Ok(data)
}

fn collect_bundle<'py>(
    py: Python<'py>,
    name: String,
    root: PathBuf,
    team: Option<String>,
    processor: bool,
    instance: Option<&Obj<'py>>,
) -> PyResult<(Bound<'py, PyDict>, crate::local_dags::BundleRefresh)> {
    let mut refresh = crate::local_dags::BundleRefresh {
        name: name.clone(),
        started: chrono::Utc::now(),
        version: Default::default(),
        files: Default::default(),
        inventory: Default::default(),
    };
    let out = BundleResults {
        name,
        root,
        team,
        dags: PyDict::new(py),
        sources: PyDict::new(py),
        warnings: PyDict::new(py),
        cycles: PyDict::new(py),
    };
    let scan = scan_folder(
        py,
        &out.root,
        Some(&out),
        processor.then_some(&mut refresh.inventory),
        instance,
    )?;
    let data = PyDict::new(py);
    data.set_item("dags", out.dags)?;
    data.set_item("sources", out.sources)?;
    data.set_item("warnings", out.warnings)?;
    data.set_item("cycles", out.cycles)?;
    let files = scan.sync_files(&out.name, &out.root, |path| {
        match claimed(py, &out.name, path) {
            Err(err) if err.is_instance_of::<PyException>(py) => {
                py.import("logging")?.call_method1(
                    "error",
                    (
                        "Cannot load the Dag importer for %s in bundle %s: %s",
                        path,
                        &out.name,
                        err.value(py),
                    ),
                )?;
                Ok(false)
            }
            result => result,
        }
    })?;
    data.set_item("errors", &files.errors)?;
    data.set_item("parsed", &files.parsed)?;
    refresh.files = files;
    Ok((data, refresh))
}

#[pyclass(frozen)]
struct LocalDagBundle {
    #[pyo3(get)]
    name: String,
    #[pyo3(get)]
    path: Py<PyAny>,
}

#[pymethods]
impl LocalDagBundle {
    #[getter]
    fn supports_versioning(&self) -> bool {
        false
    }
    fn refresh(&self) {}
    fn get_current_version(&self) {}
}

#[pyfunction]
fn local_noop() {}

// External importers receive a BaseDagBundle, including its lifecycle and
// metadata. Only the filesystem path and unversioned operations are local.
fn local_bundle_factory<'py>(
    py: Python<'py>,
    name: &str,
) -> PyResult<impl Fn(&std::path::Path) -> PyResult<Obj<'py>> + use<'py>> {
    let base = py
        .import("airflow.dag_processing.bundles.base")?
        .getattr("BaseDagBundle")?;
    let builtins = py.import("builtins")?;
    let attrs = PyDict::new(py);
    let path = py
        .import("operator")?
        .call_method1("attrgetter", ("_path",))?;
    attrs.set_item("path", builtins.call_method1("property", (path,))?)?;
    let noop = wrap_pyfunction!(local_noop, py)?;
    attrs.set_item("refresh", &noop)?;
    attrs.set_item("get_current_version", noop)?;
    let class = builtins.call_method1("type", ("LocalDagBundle", (base,), attrs))?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("name", name)?;
    let pathlib = py.import("pathlib")?;
    Ok(move |folder: &std::path::Path| {
        let bundle = class.call((), Some(&kwargs))?;
        bundle.setattr("_path", pathlib.call_method1("Path", (folder,))?)?;
        Ok(bundle)
    })
}

pub(super) fn worker_dag<'py>(
    py: Python<'py>,
    name: String,
    path: &str,
    target: &str,
) -> PyResult<Obj<'py>> {
    let conf = py.import("airflow.configuration")?.getattr("conf")?;
    let bundle = configured_bundles(&conf, false)?
        .and_then(|bundles| bundles.into_iter().find(|bundle| bundle.name == name))
        .ok_or_else(|| {
            pyo3::exceptions::PyValueError::new_err(format!("Unknown local bundle {name}"))
        })?;
    let root = bundle.root(&dags_folder(py)?);
    py.import("sys")?
        .getattr("path")?
        .call_method1("append", (&root,))?;
    let file = root.join(path);
    let out = BundleResults {
        name,
        root,
        team: None,
        dags: PyDict::new(py),
        sources: PyDict::new(py),
        warnings: PyDict::new(py),
        cycles: PyDict::new(py),
    };
    let scan = scan_folder(py, &file, Some(&out), None, None)?;
    out.dags.get_item(target)?.ok_or_else(|| {
        pyo3::exceptions::PyRuntimeError::new_err(format!(
            "Cannot load {target} from {path}: {:?}",
            scan.errors
        ))
    })
}

fn scan_folder<'py>(
    py: Python<'py>,
    folder: &std::path::Path,
    output: Option<&BundleResults<'py>>,
    mut inventory: Option<&mut crate::local_dags::Inventory>,
    instance: Option<&Obj<'py>>,
) -> PyResult<LocalDags> {
    super::provider_runtime::core_registry(py)?;
    let mut scan = LocalDags::default();
    let name = output.map(|out| out.name.as_str());
    let root = output.map_or(folder, |out| out.root.as_path());
    let Some(scope) = discovery_scope(folder) else {
        return Ok(scan);
    };
    let bundle_name = name.unwrap_or("dags-folder");
    // Keep the upstream lifecycle for installed third-party importers.
    let installed = py
        .import("sys")?
        .getattr("modules")?
        .contains("airflow.settings")?;
    let external = installed
        && (name.is_some()
            || py
                .import("airflow.configuration")?
                .getattr("conf")?
                .call_method1("getjson", ("dag_processor", "dag_importer_configs"))?
                .is_truthy()?);
    let factory = external
        .then(|| local_bundle_factory(py, bundle_name))
        .transpose()?;
    let local = |path: &std::path::Path| -> PyResult<Obj<'py>> {
        if let Some(factory) = &factory {
            return factory(path);
        }
        Ok(Bound::new(
            py,
            LocalDagBundle {
                name: bundle_name.to_owned(),
                path: py
                    .import("pathlib")?
                    .call_method1("Path", (path,))?
                    .unbind(),
            },
        )?
        .into_any())
    };
    let (bundle, scoped) = if let Some(instance) = instance {
        (instance.clone(), instance.clone())
    } else {
        (local(root)?, local(scope)?)
    };
    let sdk = py.import("airflow.sdk.importers")?;
    let registry = sdk.call_method1("get_importer_registry", (name,))?;
    let error = sdk.getattr("DagImportError")?;
    let options = PyDict::new(py);
    options.set_item(
        "safe_mode",
        py.import("airflow.configuration")?
            .getattr("conf")?
            .call_method1("getboolean", ("core", "DAG_DISCOVERY_SAFE_MODE"))?,
    )?;
    for pair in registry
        .call_method("list_dag_definitions", (&scoped,), Some(&options))?
        .try_iter()?
    {
        let (importer, item) = pair?.extract::<(Obj<'_>, Obj<'_>)>()?;
        let listing_error = item.is_instance(&error)?;
        let completion = if let Some(files) = inventory.as_deref_mut() {
            let reference: PathBuf = if listing_error {
                item.getattr("source_reference")?.extract()?
            } else {
                item.call_method1("get_relative_loc", (bundle.getattr("path")?,))?
                    .extract()?
            };
            let Some(file) = files.listed(root, &reference) else {
                continue;
            };
            Some(file)
        } else {
            None
        };
        if listing_error {
            record(&mut scan, &scoped, &item)?;
            continue;
        }
        let path = item.repr()?.extract::<String>()?;
        if scope != folder && std::path::Path::new(&path) != folder {
            continue;
        }
        if let Err(err) = import(output, &mut scan, &importer, &item, &bundle, &path) {
            if !err.is_instance_of::<PyException>(py) {
                return Err(err);
            }
            // Bundle sync persists errors reported by importers, but an
            // importer that aborts did not produce a parsing result.
            if output.is_some() {
                py.import("logging")?
                    .call_method1("error", (format!("Failed to import {path}: {err}"),))?;
            } else {
                reject(&mut scan, &path, &err, py)?;
            }
        } else if let Some(file) = completion {
            file.complete();
        }
    }
    Ok(scan)
}

fn claimed(py: Python<'_>, name: &str, path: &std::path::Path) -> PyResult<bool> {
    let registry = py
        .import("airflow.sdk.importers")?
        .call_method1("get_importer_registry", (name,))?;
    let error = registry.getattr("coordinator_importer_error")?;
    if !error.is_none() {
        return Err(PyErr::from_value(error));
    }
    let coordinator = registry.getattr("_coordinator_type")?;
    if coordinator.is_none() {
        return Ok(false);
    }
    let file = py.import("pathlib")?.getattr("Path")?.call1((path,))?;
    let importer = registry.call_method1("get_importer", (&file,))?;
    Ok(importer.is_instance(&coordinator)?
        && importer.call_method1("can_handle", (file,))?.is_truthy()?)
}
