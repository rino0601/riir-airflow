use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PySet, PyString, PyTuple};

type Obj<'p> = Bound<'p, PyAny>;

#[pyfunction]
fn safe_attribute(_env: Obj<'_>, obj: Obj<'_>, attr: Obj<'_>, _value: Obj<'_>) -> PyResult<bool> {
    Ok(!obj
        .py()
        .import("jinja2.sandbox")?
        .call_method1("is_internal_attribute", (obj, attr))?
        .is_truthy()?)
}

#[pyfunction]
fn date_filter<'p>(format: &str, value: Obj<'p>) -> PyResult<Obj<'p>> {
    if value.is_none() {
        return Ok(value);
    }
    match format {
        "ts" => value.call_method0("isoformat"),
        "ts_nodash_with_tz" => value
            .call_method0("isoformat")?
            .call_method1("replace", ("-", ""))?
            .call_method1("replace", (":", "")),
        _ => value.call_method1("strftime", (format,)),
    }
}

fn environment_type(py: Python<'_>, native: bool) -> PyResult<&Bound<'_, PyAny>> {
    static NATIVE: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
    static SANDBOX: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
    let (cache, base, name) = if native {
        (
            &NATIVE,
            py.import("jinja2.nativetypes")?,
            "NativeEnvironment",
        )
    } else {
        (
            &SANDBOX,
            py.import("jinja2.sandbox")?,
            "SandboxedEnvironment",
        )
    };
    cache
        .get_or_try_init(py, || -> PyResult<_> {
            let ns = PyDict::new(py);
            ns.set_item(
                "is_safe_attribute",
                py.import("functools")?
                    .call_method1("partialmethod", (wrap_pyfunction!(safe_attribute, py)?,))?,
            )?;
            Ok(py
                .import("builtins")?
                .getattr("type")?
                .call1((name, (base.getattr(name)?,), ns))?
                .unbind())
        })
        .map(|v| v.bind(py))
}

pub(super) fn environment<'p>(
    py: Python<'p>,
    dag: Option<&Obj<'p>>,
    native: Option<bool>,
) -> PyResult<Obj<'p>> {
    let kw = PyDict::new(py);
    kw.set_item("cache_size", 0)?;
    if native.is_some() {
        kw.set_item("extensions", vec!["jinja2.ext.do"])?;
        let jinja = py.import("jinja2")?;
        if let Some(d) = dag {
            let path = PyList::new(py, [d.getattr("folder")?])?;
            let extra = d.getattr("template_searchpath")?;
            if extra.is_truthy()? {
                path.call_method1("extend", (extra,))?;
            }
            kw.set_item("loader", jinja.call_method1("FileSystemLoader", (path,))?)?;
            kw.set_item("undefined", d.getattr("template_undefined")?)?;
            let options = d.getattr("jinja_environment_kwargs")?;
            if options.is_truthy()? {
                kw.call_method1("update", (options,))?;
            }
        } else {
            kw.set_item("undefined", jinja.getattr("StrictUndefined")?)?;
        }
    }
    let env = environment_type(py, native.unwrap_or(false))?.call((), Some(&kw))?;
    let partial = py.import("functools")?.getattr("partial")?;
    let filter = wrap_pyfunction!(date_filter, py)?;
    for (name, format) in [
        ("ds", "%Y-%m-%d"),
        ("ds_nodash", "%Y%m%d"),
        ("ts", "ts"),
        ("ts_nodash", "%Y%m%dT%H%M%S"),
        ("ts_nodash_with_tz", "ts_nodash_with_tz"),
    ] {
        env.getattr("filters")?
            .set_item(name, partial.call1((&filter, format))?)?;
    }
    if let Some(d) = dag {
        for (key, target) in [
            ("user_defined_macros", "globals"),
            ("user_defined_filters", "filters"),
        ] {
            let values = d.getattr(key)?;
            if values.is_truthy()? {
                env.getattr(target)?.call_method1("update", (values,))?;
            }
        }
    }
    Ok(env)
}

fn dag_for<'p>(s: &Obj<'p>, dag: Option<Obj<'p>>) -> PyResult<Option<Obj<'p>>> {
    if dag.is_none() && s.hasattr("get_dag")? {
        let d = s.call_method0("get_dag")?;
        return Ok((!d.is_none()).then_some(d));
    }
    Ok(dag)
}
fn preference(s: &Obj<'_>) -> PyResult<Option<bool>> {
    if s.hasattr("render_template_as_native_obj")? {
        s.getattr("render_template_as_native_obj")?.extract()
    } else {
        Ok(None)
    }
}

#[pyfunction(signature=(s,dag=None))]
fn get_template_env<'p>(s: Obj<'p>, dag: Option<Obj<'p>>) -> PyResult<Obj<'p>> {
    let dag = dag_for(&s, dag)?;
    let native = preference(&s)?;
    if native.is_none()
        && let Some(d) = &dag
    {
        let kw = PyDict::new(s.py());
        kw.set_item("force_sandboxed", false)?;
        return d.call_method("get_template_env", (), Some(&kw));
    }
    environment(s.py(), dag.as_ref(), native)
}

#[pyfunction(signature=(s,dag=None))]
fn should_render_native(s: Obj<'_>, dag: Option<Obj<'_>>) -> PyResult<bool> {
    if let Some(v) = preference(&s)? {
        return Ok(v);
    }
    match dag {
        Some(d) => d.getattr("render_template_as_native_obj")?.is_truthy(),
        None => Ok(false),
    }
}

#[pyfunction(signature=(s,template,context,dag=None))]
fn render<'p>(
    s: Obj<'p>,
    template: Obj<'p>,
    context: Obj<'p>,
    dag: Option<Obj<'p>>,
) -> PyResult<Obj<'p>> {
    let native = s
        .call_method1("_should_render_native", (dag_for(&s, dag)?,))?
        .is_truthy()?;
    s.py()
        .import("airflow.sdk.definitions.context")?
        .call_method1(
            if native {
                "render_template_as_native"
            } else {
                "render_template_to_string"
            },
            (template, context),
        )
}

fn is_file(s: &Obj<'_>, v: &Obj<'_>) -> PyResult<bool> {
    Ok(v.is_instance_of::<PyString>()
        && v.call_method1(
            "endswith",
            (PyTuple::new(
                s.py(),
                s.getattr("template_ext")?
                    .try_iter()?
                    .collect::<PyResult<Vec<_>>>()?,
            )?,),
        )?
        .is_truthy()?)
}

#[pyfunction]
fn prepare_template(_s: Obj<'_>) {}
#[pyfunction]
fn resolve_template_files<'p>(s: Obj<'p>) -> PyResult<()> {
    if s.getattr("template_ext")?.is_truthy()? {
        for field in s.getattr("template_fields")?.try_iter()? {
            let field = field?.cast_into::<PyString>()?;
            if !s.hasattr(&field)? {
                continue;
            }
            let v = s.getattr(&field)?;
            if !v.is_instance_of::<PyList>() && !is_file(&s, &v)? {
                continue;
            }
            let env = s.call_method0("get_template_env")?;
            let source = |item: &Obj<'p>| -> PyResult<Option<Obj<'p>>> {
                match env
                    .getattr("loader")
                    .and_then(|l| l.call_method1("get_source", (&env, item)))
                    .and_then(|t| t.get_item(0))
                {
                    Ok(src) => Ok(Some(src)),
                    Err(e) if e.is_instance_of::<pyo3::exceptions::PyException>(s.py()) => {
                        s.py().import("logging")?.call_method1(
                            "error",
                            ("Failed to resolve template field %s", &field),
                        )?;
                        Ok(None)
                    }
                    Err(e) => Err(e),
                }
            };
            if let Ok(list) = v.cast::<PyList>() {
                for (i, item) in list.iter().enumerate() {
                    if is_file(&s, &item)?
                        && let Some(src) = source(&item)?
                    {
                        list.set_item(i, src)?;
                    }
                }
            } else if let Some(src) = source(&v)? {
                s.setattr(&field, src)?;
            }
        }
    }
    s.call_method0("prepare_template")?;
    Ok(())
}

#[pyfunction]
fn fields(
    parent_owner: Obj<'_>,
    parent: Obj<'_>,
    template_fields: Obj<'_>,
    context: Obj<'_>,
    jinja_env: Obj<'_>,
    seen_oids: Obj<'_>,
) -> PyResult<()> {
    for name in template_fields.try_iter()? {
        let name = name?.cast_into::<PyString>()?;
        let value = parent.getattr(&name)?;
        match value.is_truthy() {
            Ok(false) => continue,
            Err(e) if !e.is_instance_of::<pyo3::exceptions::PyException>(parent.py()) => {
                return Err(e);
            }
            _ => {}
        }
        let result = if value.is_callable() {
            let kw = PyDict::new(parent.py());
            kw.set_item("context", &context)?;
            kw.set_item("jinja_env", &jinja_env)?;
            value.call((), Some(&kw))
        } else {
            parent_owner.call_method1("render_template", (value, &context, &jinja_env, &seen_oids))
        };
        parent.setattr(&name, result?)?;
    }
    Ok(())
}

#[pyfunction(signature=(s,content,context,jinja_env=None,seen_oids=None))]
fn render_template<'p>(
    s: Obj<'p>,
    content: Obj<'p>,
    context: Obj<'p>,
    jinja_env: Option<Obj<'p>>,
    seen_oids: Option<Obj<'p>>,
) -> PyResult<Obj<'p>> {
    let py = s.py();
    let seen = match seen_oids {
        Some(x) => x,
        None => PySet::empty(py)?.into_any(),
    };
    let id = content.as_ptr() as usize;
    if seen.contains(id)? {
        return Ok(content);
    }
    let env = match jinja_env {
        Some(e) if e.is_truthy()? => e,
        _ => s.call_method0("get_template_env")?,
    };
    if content.is_instance_of::<PyString>() {
        let method = if is_file(&s, &content)? {
            "get_template"
        } else {
            "from_string"
        };
        return s.call_method1("_render", (env.call_method1(method, (content,))?, context));
    }
    if content.is_instance(&py.import("os")?.getattr("PathLike")?)? {
        if let Some(module) = py
            .import("sys")?
            .getattr("modules")?
            .cast::<PyDict>()?
            .get_item("airflow.sdk.io.path")?
            && module.hasattr("ObjectStoragePath")?
            && content.is_instance(&module.getattr("ObjectStoragePath")?)?
        {
            let data = content.call_method0("serialize")?;
            let template = env.call_method1("from_string", (data.get_item("path")?,))?;
            data.set_item("path", s.call_method1("_render", (template, context))?)?;
            let kw = PyDict::new(py);
            kw.set_item("data", data)?;
            kw.set_item("version", content.getattr("__version__")?)?;
            return content.call_method("deserialize", (), Some(&kw));
        }
    } else if content.hasattr("resolve")?
        && let resolve = content.getattr("resolve")?
        && resolve.is_truthy()?
    {
        return resolve.call1((context,));
    }
    let recurse = |item: Obj<'p>| s.call_method1("render_template", (item, &context, &env, &seen));
    if let Ok(dict) = content.cast::<PyDict>() {
        let result = PyDict::new(py);
        for (k, v) in dict.iter() {
            result.set_item(k, recurse(v)?)?;
        }
        return Ok(result.into_any());
    }
    if content.is_instance_of::<PyList>()
        || content.is_instance_of::<PyTuple>()
        || content.is_instance_of::<PySet>()
    {
        let items = content
            .try_iter()?
            .map(|x| recurse(x?))
            .collect::<PyResult<Vec<_>>>()?;
        if content.is_instance_of::<PyList>() {
            return Ok(PyList::new(py, items)?.into_any());
        }
        if content.is_instance_of::<PySet>() {
            return Ok(PySet::new(py, items)?.into_any());
        }
        let tuple = PyTuple::new(py, items)?;
        return if content.is_exact_instance_of::<PyTuple>() {
            Ok(tuple.into_any())
        } else {
            content.get_type().call1(tuple)
        };
    }
    s.call_method1(
        "_render_nested_template_fields",
        (&content, context, env, seen),
    )?;
    Ok(content)
}

#[pyfunction]
fn nested_fields(
    s: Obj<'_>,
    value: Obj<'_>,
    context: Obj<'_>,
    jinja_env: Obj<'_>,
    seen_oids: Obj<'_>,
) -> PyResult<()> {
    // Providers can supply fields for foreign objects before delegating here.
    let id = value.as_ptr() as usize;
    if seen_oids.contains(id)? {
        return Ok(());
    }
    seen_oids.call_method1("add", (id,))?;
    if value.hasattr("template_fields")? {
        s.call_method1(
            "_do_render_template_fields",
            (
                &value,
                value.getattr("template_fields")?,
                context,
                jinja_env,
                seen_oids,
            ),
        )?;
    }
    Ok(())
}

pub(super) fn class(py: Python<'_>) -> PyResult<Obj<'_>> {
    static CLASS: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
    CLASS
        .get_or_try_init(py, || -> PyResult<_> {
            let ns = PyDict::new(py);
            let method = py.import("functools")?.getattr("partialmethod")?;
            for (name, f) in [
                ("get_template_env", wrap_pyfunction!(get_template_env, py)?),
                ("prepare_template", wrap_pyfunction!(prepare_template, py)?),
                (
                    "resolve_template_files",
                    wrap_pyfunction!(resolve_template_files, py)?,
                ),
                (
                    "_should_render_native",
                    wrap_pyfunction!(should_render_native, py)?,
                ),
                ("_render", wrap_pyfunction!(render, py)?),
                ("_do_render_template_fields", wrap_pyfunction!(fields, py)?),
                (
                    "_render_nested_template_fields",
                    wrap_pyfunction!(nested_fields, py)?,
                ),
                ("render_template", wrap_pyfunction!(render_template, py)?),
            ] {
                ns.set_item(name, method.call1((f,))?)?;
            }
            Ok(py
                .import("builtins")?
                .getattr("type")?
                .call1(("Templater", PyTuple::empty(py), ns))?
                .unbind())
        })
        .map(|v| v.bind(py).clone())
}
