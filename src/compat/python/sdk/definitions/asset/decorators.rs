use super::{AssetMethod, register_class};
use pyo3::{
    exceptions::{PyRuntimeError, PyTypeError, PyValueError},
    prelude::*,
    types::{IntoPyDict, PyDict, PyList, PySet, PyTuple},
};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.asset.decorators";
type Obj<'py> = Bound<'py, PyAny>;

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
    Ok(m)
}

const DAG_FIELDS: &[(&str, &str)] = &[
    ("schedule", "ScheduleArg"),
    ("is_paused_upon_creation", "bool | None"),
    ("dag_id", "str | None"),
    ("dag_display_name", "str | None"),
    ("description", "str | None"),
    ("params", "ParamsDict | None"),
    (
        "on_success_callback",
        "None | DagStateChangeCallback | list[DagStateChangeCallback]",
    ),
    (
        "on_failure_callback",
        "None | DagStateChangeCallback | list[DagStateChangeCallback]",
    ),
    (
        "access_control",
        "dict[str, dict[str, Collection[str]]] | None",
    ),
    ("owner_links", "dict[str, str]"),
    ("tags", "Collection[str]"),
];

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let assets = py.import(super::MODULE_PATH)?;
    let builtins = py.import("builtins")?;
    let field = |factory: &str| {
        py.import("attrs")?.call_method(
            "field",
            (),
            Some(&[("factory", builtins.getattr(factory)?)].into_py_dict(py)?),
        )
    };
    macro_rules! method {
        ($f:ident) => {
            Py::new(
                py,
                AssetMethod {
                    function: wrap_pyfunction!($f, m)?.unbind(),
                },
            )?
        };
    }
    m.add_function(wrap_pyfunction!(__getattr__, m)?)?;
    let options = Some(&[("kw_only", true)][..]);
    for (name, base, source) in [
        ("AssetDefinition", "Asset", "asset"),
        ("MultiAssetDefinition", "AssetAll", "asset.multi"),
    ] {
        let ns = PyDict::new(py);
        ns.set_item("__attrs_post_init__", method!(materialize))?;
        ns.set_item("iter_outlets", method!(iter_outlets))?;
        let mut fields = vec![];
        if base == "AssetAll" {
            fields.push(("name", "str"));
        }
        fields.extend([("_function", "Callable"), ("_source", source)]);
        register_class(
            m,
            name,
            &[&assets.getattr(base)?],
            "Asset materialization definition.",
            &fields,
            &ns,
            options,
        )?;
    }
    let ns = PyDict::new(py);
    for &(name, _) in DAG_FIELDS {
        match name {
            "schedule" => (),
            "owner_links" => ns.set_item(name, field("dict")?)?,
            "tags" => ns.set_item(name, field("set")?)?,
            _ => ns.set_item(name, py.None())?,
        }
    }
    ns.set_item("create_dag", method!(create_dag))?;
    let factory = register_class(
        m,
        "_DAGFactory",
        &[],
        "DAG options for asset materializations.",
        DAG_FIELDS,
        &ns,
        options,
    )?;
    let ns = PyDict::new(py);
    ns.set_item("__call__", method!(decorate))?;
    ns.set_item("name", py.None())?;
    ns.set_item("uri", py.None())?;
    ns.set_item("group", assets.getattr("Asset")?.getattr("asset_type")?)?;
    ns.set_item("extra", field("dict")?)?;
    ns.set_item("watchers", field("list")?)?;
    let asset = register_class(
        m,
        "asset",
        &[&factory],
        "Create an asset by decorating a materialization function.",
        &[
            ("name", "str | None"),
            ("uri", "str | ObjectStoragePath | None"),
            ("group", "str"),
            ("extra", "dict[str, JsonValue]"),
            ("watchers", "list[BaseTrigger]"),
        ],
        &ns,
        options,
    )?;
    let ns = PyDict::new(py);
    ns.set_item("__qualname__", "asset.multi")?;
    ns.set_item("__call__", method!(decorate_multi))?;
    let multi = register_class(
        m,
        "multi",
        &[&factory],
        "Create a one-task DAG that emits multiple assets.",
        &[("outlets", "Collection[BaseAsset]")],
        &ns,
        options,
    )?;
    asset.setattr("multi", multi)?;
    m.delattr("multi")
}

fn function_name<'p>(f: &Obj<'p>) -> PyResult<Obj<'p>> {
    let name = f.getattr("__name__")?;
    if !name.eq(f.getattr("__qualname__")?)? {
        return Err(PyValueError::new_err("nested function not supported"));
    }
    Ok(name)
}

#[pyfunction]
fn decorate<'p>(source: Obj<'p>, f: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = f.py();
    let default = function_name(&f)?;
    let name = source.getattr("name")?;
    let name = if name.is_truthy()? { name } else { default };
    let uri = source.getattr("uri")?;
    let kw = [
        (
            "uri",
            if uri.is_none() {
                name.clone()
            } else {
                uri.str()?.into_any()
            },
        ),
        ("name", name),
        ("extra", source.getattr("extra")?),
        ("group", source.getattr("group")?),
        ("function", f),
        ("source", source),
    ]
    .into_py_dict(py)?;
    py.import(MODULE_PATH)?
        .call_method("AssetDefinition", (), Some(&kw))
}

#[pyfunction]
fn decorate_multi<'p>(source: Obj<'p>, f: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = f.py();
    let name = function_name(&f)?;
    if !source.getattr("outlets")?.is_truthy()? {
        return Err(PyValueError::new_err("no outlets provided"));
    }
    let kw = [("name", name), ("function", f), ("source", source)].into_py_dict(py)?;
    py.import(MODULE_PATH)?
        .call_method("MultiAssetDefinition", (), Some(&kw))
}

#[pyfunction(signature=(source,*,default_dag_id))]
fn create_dag<'p>(source: Obj<'p>, default_dag_id: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = source.py();
    let kw = PyDict::new(py);
    let id = source.getattr("dag_id")?;
    let id = if id.is_truthy()? { id } else { default_dag_id };
    for &(name, _) in DAG_FIELDS {
        let value = source.getattr(name)?;
        if matches!(name, "dag_id" | "dag_display_name") && !value.is_truthy()? {
            kw.set_item(name, &id)?;
        } else {
            kw.set_item(name, value)?;
        }
    }
    kw.set_item("catchup", false)?;
    kw.set_item("auto_register", true)?;
    py.import("airflow.sdk.definitions.dag")?
        .call_method("DAG", (), Some(&kw))
}

#[pyfunction]
fn iter_outlets(definition: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = definition.py();
    if definition.is_instance(&py.import(MODULE_PATH)?.getattr("MultiAssetDefinition")?)? {
        Ok(definition.getattr("objects")?.try_iter()?.into_any())
    } else {
        Ok(PyTuple::new(py, [definition])?.try_iter()?.into_any())
    }
}

#[pyfunction]
fn materialize(definition: Obj<'_>) -> PyResult<()> {
    let py = definition.py();
    let source = definition.getattr("_source")?;
    let f = definition.getattr("_function")?;
    let name =
        if definition.is_instance(&py.import(MODULE_PATH)?.getattr("MultiAssetDefinition")?)? {
            definition.setattr("objects", source.getattr("outlets")?)?;
            f.getattr("__name__")?
        } else {
            definition.getattr("name")?
        };
    let dag = source.call_method(
        "create_dag",
        (),
        Some(&[("default_dag_id", name)].into_py_dict(py)?),
    )?;
    dag.call_method0("__enter__")?;
    let result = instantiate(&definition, &f);
    match &result {
        Ok(()) => dag.call_method1("__exit__", (py.None(), py.None(), py.None()))?,
        Err(e) => dag.call_method1("__exit__", (e.get_type(py), e.value(py), e.traceback(py)))?,
    };
    result
}

fn parameters<'p>(f: &Obj<'p>) -> PyResult<Obj<'p>> {
    f.py()
        .import("inspect")?
        .call_method1("signature", (f,))?
        .getattr("parameters")?
        .call_method0("values")
}

fn instantiate(definition: &Obj<'_>, f: &Obj<'_>) -> PyResult<()> {
    let py = f.py();
    let outlets = PyList::new(
        py,
        definition
            .call_method0("iter_outlets")?
            .try_iter()?
            .collect::<PyResult<Vec<_>>>()?,
    )?;
    if py
        .import("builtins")?
        .call_method1("getattr", (f, "_airflow_is_task_decorator", false))?
        .is_truthy()?
    {
        let kw = f.getattr("kwargs")?;
        if kw.contains("outlets")? {
            return Err(PyTypeError::new_err(
                "@task decorator with 'outlets' argument is not supported in @asset",
            ));
        }
        kw.set_item("outlets", outlets)?;
        f.call0()?;
        return Ok(());
    }
    let asset = py.import(super::MODULE_PATH)?.getattr("Asset")?;
    let inlets = PyList::empty(py);
    for p in parameters(f)?.try_iter()? {
        let p = p?;
        let name = p.getattr("name")?.extract::<String>()?;
        let kind = p.getattr("kind")?;
        let required = p.getattr("default")?.is(&p.getattr("empty")?);
        if kind.eq(p.getattr("VAR_POSITIONAL")?)? || kind.eq(p.getattr("VAR_KEYWORD")?)? {
            let stars = if kind.eq(p.getattr("VAR_POSITIONAL")?)? {
                "*"
            } else {
                "**"
            };
            return Err(PyTypeError::new_err(format!(
                "wildcard '{stars}{name}' is not supported in @asset"
            )));
        }
        if required && kind.eq(p.getattr("POSITIONAL_ONLY")?)? {
            return Err(PyTypeError::new_err(format!(
                "positional-only argument '{name}' without a default is not supported in @asset"
            )));
        }
        if required && !matches!(name.as_str(), "self" | "context" | "outlet_events") {
            inlets.append(asset.call_method(
                "ref",
                (),
                Some(&[("name", name)].into_py_dict(py)?),
            )?)?;
        }
    }
    let kw = PyDict::new(py);
    kw.set_item("task_id", f.getattr("__name__")?)?;
    kw.set_item("python_callable", f)?;
    kw.set_item("inlets", inlets)?;
    kw.set_item("outlets", outlets)?;
    // Inherit PythonOperator defaults and initialization behavior.
    let task = py
        .import(MODULE_PATH)?
        .call_method("_AssetMainOperator", (), Some(&kw))?;
    task.setattr("_definition_name", definition.getattr("name")?)
}

fn fetch(name: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = name.py();
    let comms = py.import("airflow.sdk.execution_time.comms")?;
    let request = comms.call_method(
        "GetAssetByName",
        (),
        Some(&[("name", name)].into_py_dict(py)?),
    )?;
    let response = py
        .import("airflow.sdk.execution_time.task_runner")?
        .getattr("SUPERVISOR_COMMS")?
        .call_method1("send", (request,))?;
    if response.is_none() {
        return Err(PyRuntimeError::new_err("Empty non-error response received"));
    }
    if response.is_instance(&comms.getattr("ErrorResponse")?)? {
        return Err(PyErr::from_value(
            py.import("airflow.sdk.exceptions")?
                .getattr("AirflowRuntimeError")?
                .call1((response,))?,
        ));
    }
    let data = response.call_method(
        "model_dump",
        (),
        Some(&[("exclude", PySet::new(py, ["type"])?)].into_py_dict(py)?),
    )?;
    py.import(super::MODULE_PATH)?
        .call_method("Asset", (), Some(data.cast()?))
}

#[pyfunction]
fn determine_kwargs<'p>(task: Obj<'p>, context: Obj<'p>) -> PyResult<Bound<'p, PyDict>> {
    let kw = PyDict::new(task.py());
    for p in parameters(&task.getattr("python_callable")?)?.try_iter()? {
        let p = p?;
        let name = p.getattr("name")?;
        let default = p.getattr("default")?;
        let value = match name.extract::<String>()?.as_str() {
            "self" => fetch(task.getattr("_definition_name")?)?,
            "context" => context.clone(),
            "outlet_events" => context.get_item("outlet_events")?,
            _ if default.is(&p.getattr("empty")?) => fetch(name.clone())?,
            _ => default,
        };
        kw.set_item(name, value)?;
    }
    Ok(kw)
}

#[pyfunction(pass_module)]
fn __getattr__<'py>(m: &Bound<'py, PyModule>, name: &str) -> PyResult<Obj<'py>> {
    if name != "_AssetMainOperator" {
        return Err(pyo3::exceptions::PyAttributeError::new_err(name.to_owned()));
    }
    let py = m.py();
    let operator = py
        .import("airflow.providers.standard.operators.python")?
        .getattr("PythonOperator")?;
    let ns = PyDict::new(py);
    ns.set_item(
        "determine_kwargs",
        Py::new(
            py,
            AssetMethod {
                function: wrap_pyfunction!(determine_kwargs, m)?.unbind(),
            },
        )?,
    )?;
    register_class(
        m,
        "_AssetMainOperator",
        &[&operator],
        "Execute an asset materialization.",
        &[],
        &ns,
        None,
    )
}
