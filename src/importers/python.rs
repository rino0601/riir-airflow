use super::*;
use pyo3::exceptions::{PyFileNotFoundError, PyImportError, PyKeyboardInterrupt};
use pyo3::types::{PyBytes, PyFloat, PyInt};

const DAG_FILE: &str = "airflow.sdk._shared.module_loading.dag_file";

// importlib owns compilation and execution of external DAGs. Both loaders
// obtain bytes from the definition, including archive and custom sources.
#[pyfunction]
fn get_filename<'py>(slf: &Obj<'py>, _fullname: &str) -> PyResult<Bound<'py, PyString>> {
    slf.getattr("definition")?.repr()
}
#[pyfunction]
fn get_data<'py>(slf: &Obj<'py>, path: &Obj<'py>) -> PyResult<Obj<'py>> {
    let def = slf.getattr("definition")?;
    if !path.eq(def.repr()?)? {
        return Err(PyFileNotFoundError::new_err(path.to_string()));
    }
    def.call_method0("read_bytes")
}
#[pyfunction]
fn get_code<'py>(slf: &Obj<'py>, _fullname: &str) -> PyResult<Obj<'py>> {
    let py = slf.py();
    let def = slf.getattr("definition")?;
    let bytes = def.call_method0("read_bytes")?;
    let data = bytes.cast::<PyBytes>()?.as_bytes();
    let util = py.import("importlib.util")?;
    if data.len() < 16
        || !util
            .getattr("MAGIC_NUMBER")?
            .eq(PyBytes::new(py, &data[..4]))?
    {
        return Err(PyImportError::new_err(format!(
            "Incompatible or corrupt bytecode for {}",
            def.repr()?
        )));
    }
    if data[4] & !3 != 0 || data[5..8] != [0; 3] {
        return Err(PyImportError::new_err(format!(
            "Invalid bytecode flags for {}",
            def.repr()?
        )));
    }
    let code = py
        .import("marshal")?
        .call_method1("loads", (PyBytes::new(py, &data[16..]),))?;
    if !code.is_instance(&py.import("types")?.getattr("CodeType")?)? {
        return Err(PyImportError::new_err(format!(
            "Bytecode for {} does not contain a code object",
            def.repr()?
        )));
    }
    Ok(code)
}
#[pyfunction(signature=(slf,extensions=None))]
fn __init__(slf: &Obj<'_>, extensions: Option<&Obj<'_>>) -> PyResult<()> {
    if let Some(exts) = extensions {
        slf.setattr("supported_extensions", _normalize_extensions(exts)?)?;
    }
    Ok(())
}
#[pyfunction]
fn might_contain_dag(_slf: &Obj<'_>, definition: &Obj<'_>, safe_mode: bool) -> PyResult<bool> {
    let py = definition.py();
    let kw = PyDict::new(py);
    kw.set_item("conf", conf(py)?)?;
    kw.set_item("safe_mode", safe_mode)?;
    py.import(DAG_FILE)?
        .call_method("might_contain_dag", (definition,), Some(&kw))?
        .is_truthy()
}
#[pyfunction(signature=(slf,bundle,*,safe_mode=true))]
fn list_dag_definitions<'py>(
    slf: &Obj<'py>,
    bundle: &Obj<'py>,
    safe_mode: bool,
) -> PyResult<Obj<'py>> {
    let root = bundle.getattr("path")?;
    let out = PyList::empty(slf.py());
    for d in find_file_dag_definitions(&root, &slf.getattr("supported_extensions")?)?.try_iter()? {
        let d = d?;
        match slf
            .call_method1("might_contain_dag", (&d, safe_mode))
            .and_then(|b| b.is_truthy())
        {
            Ok(true) => out.append(d)?,
            Ok(false) => (),
            Err(e) => out.append(discovery_error(&d, &root, "Dag file", e)?)?,
        }
    }
    out.call_method0("__iter__")
}
#[pyfunction(signature=(slf,definition,dag_id=None))]
fn get_source_code<'py>(
    slf: &Obj<'py>,
    definition: &Obj<'py>,
    dag_id: Option<&str>,
) -> PyResult<Obj<'py>> {
    let _ = dag_id;
    let py = slf.py();
    let source = if get_file_suffix(definition)?.eq(".pyc")? {
        PyString::new(
            py,
            "# Sourceless bytecode (.pyc) — source code not available\n",
        )
        .into_any()
    } else {
        let kw = PyDict::new(py);
        kw.set_item("encoding", "utf-8")?;
        definition.call_method("read_text", (), Some(&kw))?
    };
    base(py, "DagSourceCode")?.call1((source, "python"))
}

fn execute<'py>(definition: &Obj<'py>, name: &Obj<'py>, modules: &Obj<'py>) -> PyResult<Obj<'py>> {
    let py = definition.py();
    let util = py.import("importlib.util")?;
    let loaders = py.import(PYTHON)?;
    let loader = if get_file_suffix(definition)?.eq(".pyc")? {
        loaders.call_method1("_BytecodeLoader", (name, definition.repr()?))?
    } else {
        loaders.call_method0("_SourceLoader")?
    };
    loader.setattr("definition", definition)?;
    let spec = util.call_method1("spec_from_loader", (name, &loader))?;
    let module = util.call_method1("module_from_spec", (spec,))?;
    modules.set_item(name, &module)?;
    loader.call_method1("exec_module", (&module,))?;
    Ok(module)
}

fn timeout<'py>(reference: &Obj<'py>) -> PyResult<Obj<'py>> {
    let py = reference.py();
    let seconds = match py
        .import("airflow.settings")
        .and_then(|s| s.call_method1("get_dagbag_import_timeout", (reference,)))
    {
        Ok(s) => s,
        Err(e)
            if e.is_instance_of::<PyImportError>(py)
                || e.is_instance_of::<PyAttributeError>(py) =>
        {
            PyFloat::new(py, 30.).into_any()
        }
        Err(e) => return Err(e),
    };
    if !seconds.is_instance_of::<PyInt>() && !seconds.is_instance_of::<PyFloat>() {
        return Err(registry::config_error(
            py,
            format!("Value ({seconds}) from get_dagbag_import_timeout must be int or float"),
        ));
    }
    if seconds.le(0)? {
        return py.import("contextlib")?.call_method0("nullcontext");
    }
    let msg = format!(
        "DagBag import timeout for {reference} after {seconds}s.\nPlease take a look at these docs to improve your DAG import time:\n* https://airflow.apache.org/docs/apache-airflow/stable/best-practices.html#top-level-python-code\n* https://airflow.apache.org/docs/apache-airflow/stable/best-practices.html#reducing-dag-complexity"
    );
    py.import("airflow.sdk.execution_time.timeout")?
        .call_method1("timeout", (seconds, msg))
}

fn record_error(result: &Obj<'_>, reference: &Obj<'_>, e: PyErr, limited: bool) -> PyResult<()> {
    let py = result.py();
    let kw = PyDict::new(py);
    let config = conf(py)?;
    if !limited
        || config
            .call_method1("getboolean", ("core", "dagbag_import_error_tracebacks"))?
            .is_truthy()?
    {
        let options = PyDict::new(py);
        if limited {
            let depth =
                config.call_method1("getint", ("core", "dagbag_import_error_traceback_depth"))?;
            options.set_item("limit", depth.neg()?)?;
        }
        let lines = py.import("traceback")?.call_method(
            "format_exception",
            (e.get_type(py), e.value(py), e.traceback(py)),
            Some(&options),
        )?;
        kw.set_item(
            "stacktrace",
            PyString::new(py, "").call_method1("join", (lines,))?,
        )?;
    }
    let error = base(py, "DagImportError")?.call((reference, e.value(py).str()?), Some(&kw))?;
    result.getattr("errors")?.call_method1("append", (error,))?;
    Ok(())
}
fn load<'py>(
    definition: &Obj<'py>,
    ctx: &Obj<'py>,
    result: &Obj<'py>,
) -> PyResult<Option<Obj<'py>>> {
    let py = definition.py();
    let reference = definition.repr()?;
    let name = py
        .import(DAG_FILE)?
        .call_method1("get_unique_dag_module_name", (&reference,))?;
    let modules = py.import("sys")?.getattr("modules")?;
    modules.call_method1("pop", (&name, py.None()))?;
    within(&timeout(&reference)?, |_| {
        ctx.setattr("current_autoregister_module_name", &name)?;
        let loaded = definition
            .call_method0("import_context")
            .and_then(|cm| within(&cm, |_| execute(definition, &name, &modules)));
        ctx.setattr("current_autoregister_module_name", py.None())?;
        match loaded {
            Ok(module) => Ok(Some(module)),
            Err(e) => {
                modules.call_method1("pop", (&name, py.None()))?;
                ctx.getattr("autoregistered_dags")?.call_method0("clear")?;
                if e.is_instance_of::<PyKeyboardInterrupt>(py) {
                    return Err(e);
                }
                record_error(result, &reference, e, true)?;
                Ok(None)
            }
        }
    })
}
#[pyfunction]
fn import_definition<'py>(
    _slf: &Obj<'py>,
    definition: &Obj<'py>,
    bundle: &Obj<'py>,
) -> PyResult<Obj<'py>> {
    let py = definition.py();
    let result = base(py, "DagImportResult")?.call1((definition,))?;
    let ctx = py
        .import("airflow.sdk.definitions._internal.contextmanager")?
        .getattr("DagContext")?;
    let registered = ctx.getattr("autoregistered_dags")?;
    registered.call_method0("clear")?;
    let kw = PyDict::new(py);
    kw.set_item("record", true)?;
    let catch = py
        .import("warnings")?
        .call_method("catch_warnings", (), Some(&kw))?;
    let loaded = within(&catch, |warnings| {
        Ok((load(definition, &ctx, &result)?, warnings))
    });
    let (module, warnings) = match loaded {
        Ok(pair) => pair,
        Err(e) => {
            if !e.is_instance_of::<PyException>(py)
                || e.matches(
                    py,
                    py.import("airflow.sdk.exceptions")?
                        .getattr("AirflowConfigException")?,
                )?
            {
                return Err(e);
            }
            record_error(&result, definition.repr()?.as_any(), e, false)?;
            return Ok(result);
        }
    };
    for w in warnings.try_iter()? {
        let w = w?;
        let category = w.getattr("category")?;
        let package = category.getattr("__module__")?;
        let mut name = category.getattr("__name__")?.to_string();
        if !package.eq("builtins")? {
            name = format!("{package}.{name}");
        }
        let warning = base(py, "DagImportWarning")?.call1((
            definition.repr()?,
            w.getattr("message")?.str()?,
            name,
            w.getattr("lineno")?,
        ))?;
        result
            .getattr("warnings")?
            .call_method1("append", (warning,))?;
    }
    if let Some(module) = module {
        let dag_type = py.import("airflow.sdk.definitions.dag")?.getattr("DAG")?;
        let dags = PySet::empty(py)?;
        for obj in module
            .getattr("__dict__")?
            .call_method0("values")?
            .try_iter()?
        {
            let obj = obj?;
            if obj.is_instance(&dag_type)? {
                dags.add((obj, &module))?;
            }
        }
        dags.call_method1("update", (&registered,))?;
        registered.call_method0("clear")?;
        for pair in dags.iter() {
            let dag = pair.get_item(0)?;
            dag.setattr("bundle_name", bundle.getattr("name")?)?;
            dag.setattr("fileloc", definition.repr()?)?;
            dag.setattr(
                "relative_fileloc",
                definition.call_method1("get_relative_loc", (bundle.getattr("path")?,))?,
            )?;
            result.getattr("dags")?.call_method1("append", (dag,))?;
        }
    }
    Ok(result)
}
pub(super) fn install(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    class(
        m,
        "_SourceLoader",
        py.import("importlib.abc")?.getattr("SourceLoader")?,
        &methods!(m, get_filename, get_data),
    )?;
    class(
        m,
        "_BytecodeLoader",
        py.import("importlib.machinery")?
            .getattr("SourcelessFileLoader")?,
        &methods!(m, get_code),
    )?;
    let ns = methods!(
        m,
        __init__,
        might_contain_dag,
        list_dag_definitions,
        get_source_code,
        import_definition
    );
    ns.set_item(
        "can_handle",
        py.import("functools")?
            .call_method1("partialmethod", (wrap_pyfunction!(handles_suffix, m)?,))?,
    )?;
    ns.set_item("supported_extensions", vec![".py", ".pyc"])?;
    class(
        m,
        "PythonDagImporter",
        base(py, "AbstractDagImporter")?,
        &ns,
    )?;
    Ok(())
}
