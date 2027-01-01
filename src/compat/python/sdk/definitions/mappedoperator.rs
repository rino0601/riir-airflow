use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{IntoPyDict, PyByteArray, PyBytes, PyDict, PyList, PyString};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.mappedoperator";

const OPERATOR: &str = "airflow.sdk.bases.operator";
const DUPLICATE: &str = "unmappable or already specified";
const IDENTITY: [&str; 5] = ["task_id", "dag", "task_group", "start_date", "end_date"];
type Obj<'p> = Bound<'p, PyAny>;
type Dict<'p> = Bound<'p, PyDict>;
fn sym<'p>(py: Python<'p>, module: &str, name: &str) -> PyResult<Obj<'p>> {
    py.import(module)?.getattr(name)
}
fn xcom(py: Python<'_>) -> PyResult<Obj<'_>> {
    sym(py, "airflow.sdk.definitions.xcom_arg", "XComArg")
}

// Standalone OperatorPartial owns its input without registering private SDK modules.
#[pyclass(frozen)]
struct MappingInput {
    #[pyo3(get)]
    value: Py<PyAny>,
    #[pyo3(get, name = "EXPAND_INPUT_TYPE")]
    kind: &'static str,
}

#[pymethods]
impl MappingInput {
    fn __deepcopy__(&self, memo: Dict<'_>) -> PyResult<Self> {
        let py = memo.py();
        Ok(Self {
            value: py
                .import("copy")?
                .call_method1("deepcopy", (self.value.bind(py), memo))?
                .unbind(),
            kind: self.kind,
        })
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        let name = if self.kind == "list-of-dicts" {
            "ListOfDictsExpandInput"
        } else {
            "DictOfListsExpandInput"
        };
        Ok(format!("{name}(value={})", self.value.bind(py).repr()?))
    }

    fn iter_references<'p>(&self, py: Python<'p>) -> PyResult<Obj<'p>> {
        let input = self.value.bind(py);
        let class = xcom(py)?;
        if input.is_instance(&class)? {
            return input.call_method0("iter_references");
        }
        let items = if self.kind == "dict-of-lists" {
            input.call_method0("values")?
        } else {
            input.clone()
        };
        let refs = PyList::empty(py);
        for item in items.try_iter()? {
            let item = item?;
            if item.is_instance(&class)? {
                refs.call_method1("extend", (item.call_method0("iter_references")?,))?;
            }
        }
        Ok(refs.try_iter()?.into_any())
    }

    fn resolve<'p>(&self, context: Obj<'p>) -> PyResult<(Obj<'p>, Obj<'p>)> {
        let py = context.py();
        let index = context
            .get_item("ti")?
            .getattr("map_index")?
            .extract::<usize>()?;
        let seen = pyo3::types::PySet::empty(py)?;
        let resolve = |value: Obj<'p>| -> PyResult<Obj<'p>> {
            if value.is_instance(&xcom(py)?)? {
                value.call_method1("resolve", (&context,))
            } else {
                Ok(value)
            }
        };
        let input = self.value.bind(py);
        if self.kind == "list-of-dicts" {
            let rows = resolve(input.clone())?;
            let row = resolve(rows.get_item(index)?)?;
            return Ok((row, seen.into_any()));
        }
        let mut fields = Vec::new();
        for (name, source) in input.cast::<PyDict>()?.iter() {
            let values = resolve(source.clone())?;
            let dynamic = !source.is(&values);
            let values = if values.is_instance(&sym(py, "collections.abc", "Mapping")?)? {
                py.get_type::<PyList>()
                    .call1((values.call_method0("items")?,))?
            } else {
                values
            };
            fields.push((name, values, dynamic));
        }
        let indices = crate::dag_test::product_indices(
            index,
            fields
                .iter()
                .map(|(_, v, _)| v.len())
                .collect::<PyResult<_>>()?,
        )
        .ok_or_else(|| PyValueError::new_err("invalid map index"))?;
        let result = PyDict::new(py);
        for ((key, values, dynamic), i) in fields.into_iter().zip(indices) {
            let value = values.get_item(i)?;
            if dynamic {
                seen.add(sym(py, "builtins", "id")?.call1((&value,))?)?;
            }
            result.set_item(key, value)?;
        }
        Ok((result.into_any(), seen.into_any()))
    }
}

pub(crate) fn mapping_input(value: Obj<'_>, kwargs: bool) -> PyResult<Obj<'_>> {
    let py = value.py();
    let kind = if kwargs {
        "list-of-dicts"
    } else {
        "dict-of-lists"
    };
    Ok(Bound::new(
        py,
        MappingInput {
            value: value.unbind(),
            kind,
        },
    )?
    .into_any())
}

#[pyclass(frozen)]
pub(crate) struct MappedArgument {
    #[pyo3(get)]
    pub input: Py<PyAny>,
    #[pyo3(get)]
    pub key: String,
}

#[pymethods]
impl MappedArgument {
    fn __deepcopy__(&self, memo: Dict<'_>) -> PyResult<Self> {
        let py = memo.py();
        Ok(Self {
            input: py
                .import("copy")?
                .call_method1("deepcopy", (self.input.bind(py), memo))?
                .unbind(),
            key: self.key.clone(),
        })
    }

    fn resolve<'p>(&self, context: Obj<'p>) -> PyResult<Obj<'p>> {
        self.input
            .bind(context.py())
            .call_method1("resolve", (context,))?
            .get_item(0)?
            .get_item(&self.key)
    }

    fn iter_references<'p>(&self, py: Python<'p>) -> PyResult<Obj<'p>> {
        self.input.bind(py).call_method0("iter_references")
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        Ok(format!(
            "MappedArgument(_input={}, _key={})",
            self.input.bind(py).repr()?,
            PyString::new(py, &self.key).repr()?
        ))
    }
}

pub(super) fn is_expand_input(value: &Obj<'_>) -> bool {
    value.is_instance_of::<MappingInput>() || value.is_instance_of::<MappedArgument>()
}

pub(crate) fn is_mappable(value: &Obj<'_>) -> PyResult<bool> {
    let py = value.py();
    Ok(!value.is_instance_of::<PyString>()
        && (value.is_instance(&sym(py, "collections.abc", "Mapping")?)?
            || value.is_instance(&sym(py, "collections.abc", "Sequence")?)?
            || value.is_instance(&xcom(py)?)?
            || value.is_instance_of::<MappedArgument>()))
}

#[pyfunction]
fn mapped_repr(s: Obj<'_>) -> PyResult<String> {
    Ok(format!(
        "<Mapped({}): {}>",
        s.getattr("task_type")?,
        s.getattr("task_id")?
    ))
}
#[pyfunction]
fn get_dag(s: Obj<'_>) -> PyResult<Obj<'_>> {
    s.getattr("dag")
}
#[pyfunction]
fn prepare(s: Obj<'_>) -> Obj<'_> {
    s
}
#[pyfunction]
fn serialize(s: Obj<'_>) -> PyResult<(Obj<'_>, Obj<'_>)> {
    Ok((
        crate::compat::datamodels::class(s.py(), "DagAttributeTypes")?.getattr("OP")?,
        s.getattr("task_id")?,
    ))
}
#[pyfunction]
fn serialized_fields(cls: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = cls.py();
    let fields =
        sym(py, "attrs", "fields_dict")?.call1((sym(py, MODULE_PATH, "MappedOperator")?,))?;
    sym(py, "builtins", "frozenset")?
        .call1((fields,))?
        .call_method1(
            "difference",
            ([
                "_is_empty",
                "_can_skip_downstream",
                "dag",
                "deps",
                "expand_input",
                "task_group",
                "upstream_task_ids",
                "_is_setup",
                "_is_teardown",
                "_on_failure_fail_dagrun",
                "operator_class",
                "_needs_expansion",
                "partial_kwargs",
                "operator_extra_links",
                "is_stub",
            ],),
        )
}

#[pyfunction]
fn initialize(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add_function(wrap_pyfunction!(validate_mapping_kwargs, m)?)?;
    m.add_function(wrap_pyfunction!(is_mappable_value, m)?)?;
    m.add_function(wrap_pyfunction!(_is_container, m)?)?;
    m.add_function(wrap_pyfunction!(ensure_xcomarg_return_value, m)?)?;
    m.add_function(wrap_pyfunction!(prevent_duplicates, m)?)?;
    let attrs = py.import("attrs")?;
    let method = sym(py, "functools", "partialmethod")?;
    let class = sym(py, "builtins", "type")?;
    macro_rules! methods {
        ($ns:expr, $($name:literal => $func:ident),* $(,)?) => {
            $($ns.set_item($name, method.call1((wrap_pyfunction!($func, m)?,))?)?;)*
        };
    }
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    for k in ["operator_class", "kwargs", "params"] {
        ns.set_item(k, attrs.call_method0("field")?)?;
    }
    ns.set_item(
        "_expand_called",
        attrs.call_method("field", (), Some(&[("default", false)].into_py_dict(py)?))?,
    )?;
    methods!(
        ns,
        "__attrs_post_init__" => validate_partial,
        "__repr__" => partial_repr,
        "__del__" => warn_unused,
        "expand" => expand,
        "expand_kwargs" => expand_kwargs,
        "_expand" => build,
    );
    let partial = class.call1(("OperatorPartial", (), ns))?;
    m.add(
        "OperatorPartial",
        attrs.call_method(
            "define",
            (partial,),
            Some(&[("kw_only", true), ("repr", false)].into_py_dict(py)?),
        )?,
    )?;

    // Keep attrs fields for SDK serialization and inheritance by decorated operators.
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    for k in [
        "operator_class",
        "expand_input",
        "partial_kwargs",
        "params",
        "operator_extra_links",
        "template_ext",
        "template_fields",
        "template_fields_renderers",
        "ui_color",
        "ui_fgcolor",
        "_is_empty",
        "_can_skip_downstream",
        "_task_module",
        "task_type",
        "_operator_name",
        "start_trigger_args",
        "start_from_trigger",
        "_disallow_kwargs_override",
        "_expand_input_attr",
    ]
    .into_iter()
    .chain(IDENTITY)
    {
        ns.set_item(k, attrs.call_method0("field")?)?;
    }
    for (k, default) in [
        ("_is_mapped", true),
        ("_is_sensor", false),
        ("is_stub", false),
        ("_needs_expansion", true),
        ("returns_dag_result", false),
    ] {
        ns.set_item(
            k,
            attrs.call_method(
                "field",
                (),
                Some(&[("default", default), ("init", k != "_is_mapped")].into_py_dict(py)?),
            )?,
        )?;
    }
    for k in ["upstream_task_ids", "downstream_task_ids"] {
        let opts = [("init", false)].into_py_dict(py)?;
        opts.set_item("factory", sym(py, "builtins", "set")?)?;
        ns.set_item(k, attrs.call_method("field", (), Some(&opts))?)?;
    }
    ns.set_item("__hash__", method.call1((sym(py, "builtins", "id")?,))?)?;
    ns.set_item(
        "get_serialized_fields",
        sym(py, "builtins", "classmethod")?.call1((wrap_pyfunction!(serialized_fields, m)?,))?,
    )?;
    methods!(
        ns,
        "__repr__" => mapped_repr,
        "__attrs_post_init__" => attach,
        "get_dag" => get_dag,
        "serialize_for_task_group" => serialize,
        "_expand_mapped_kwargs" => resolve,
        "_get_unmap_kwargs" => merge,
        "unmap" => unmap,
        "_get_specified_expand_input" => input,
        "prepare_for_execution" => prepare,
        "iter_mapped_dependencies" => dependencies,
        "render_template_fields" => render,
        "expand_start_trigger_args" => trigger,
    );
    install(m, &ns)?;
    let mapped = class.call1((
        "MappedOperator",
        (sym(py, OPERATOR, "AbstractOperator")?,),
        ns,
    ))?;
    m.add(
        "MappedOperator",
        attrs.call_method(
            "define",
            (mapped,),
            Some(&[("kw_only", true), ("getstate_setstate", false)].into_py_dict(py)?),
        )?,
    )?;
    Ok(())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();
    Ok(MODULE
        .get_or_try_init(py, || -> PyResult<_> {
            let m = PyModule::new(py, MODULE_PATH)?;
            m.add("_riir_exec_module", wrap_pyfunction!(initialize, &m)?)?;
            Ok(m.unbind())
        })?
        .bind(py)
        .clone())
}

#[pyfunction]
fn attach(s: Obj<'_>) -> PyResult<()> {
    if !s.call_method0("get_closest_mapped_task_group")?.is_none() {
        return Err(pyo3::exceptions::PyNotImplementedError::new_err(
            "operator expansion in an expanded task group is not yet supported",
        ));
    }
    for (k, method) in [("task_group", "add"), ("dag", "add_task")] {
        let parent = s.getattr(k)?;
        if parent.is_truthy()? {
            parent.call_method1(method, (&s,))?;
        }
    }
    let apply = xcom(s.py())?.getattr("apply_upstream_relationship")?;
    apply.call1((&s, input(s.clone())?.getattr("value")?))?;
    let fields = s.getattr("template_fields")?;
    for (k, v) in s.getattr("partial_kwargs")?.cast::<PyDict>()?.iter() {
        if fields.contains(k)? {
            apply.call1((&s, v))?;
        }
    }
    Ok(())
}

#[pyfunction]
fn input(s: Obj<'_>) -> PyResult<Obj<'_>> {
    s.getattr(s.getattr("_expand_input_attr")?.cast::<PyString>()?)
}
#[pyfunction]
fn dependencies(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = s.py();
    let refs = xcom(py)?.call_method1("iter_xcom_references", (input(s)?.getattr("value")?,))?;
    sym(py, "builtins", "map")?.call1((sym(py, "operator", "itemgetter")?.call1((0,))?, refs))
}
#[pyfunction]
fn resolve<'p>(s: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    input(s)?.call_method1("resolve", (context,))
}

#[pyfunction(signature=(s,mapped_kwargs,*,strict))]
fn merge<'p>(s: Obj<'p>, mapped_kwargs: Obj<'p>, strict: bool) -> PyResult<Dict<'p>> {
    let partial = s.getattr("partial_kwargs")?;
    if strict {
        prevent_duplicates(partial.clone(), mapped_kwargs.clone(), DUPLICATE)?;
    }
    let args = PyDict::new(s.py());
    for k in IDENTITY {
        args.set_item(k, s.getattr(k)?)?;
    }
    args.call_method1("update", (partial,))?;
    args.call_method1("update", (&mapped_kwargs,))?;
    let params = sym(s.py(), "copy", "copy")?.call1((s.getattr("params")?,))?;
    if mapped_kwargs.contains("params")? {
        params.call_method1("update", (mapped_kwargs.get_item("params")?,))?;
    }
    args.set_item("params", params)?;
    Ok(args)
}

#[pyfunction]
fn unmap<'p>(s: Obj<'p>, resolve: Obj<'p>) -> PyResult<Obj<'p>> {
    // TaskFlow owns the split between callable and operator arguments.
    let flags = [("strict", s.getattr("_disallow_kwargs_override")?)].into_py_dict(s.py())?;
    let args = s
        .call_method("_get_unmap_kwargs", (resolve,), Some(&flags))?
        .cast_into::<PyDict>()?;
    let attrs = PyDict::new(s.py());
    for k in ["is_setup", "is_teardown", "on_failure_fail_dagrun"] {
        attrs.set_item(k, args.call_method1("pop", (k, false))?)?;
    }
    args.set_item("task_id", s.getattr("task_id")?)?;
    args.set_item("_airflow_from_mapped", true)?;
    let op = s.getattr("operator_class")?.call((), Some(&args))?;
    for (key, v) in attrs.iter() {
        op.setattr(key.cast::<PyString>()?, v)?;
    }
    for k in [
        "returns_dag_result",
        "downstream_task_ids",
        "upstream_task_ids",
    ] {
        op.setattr(k, s.getattr(k)?)?;
    }
    Ok(op)
}

#[pyfunction(signature=(s,context,jinja_env=None))]
fn render<'p>(s: Obj<'p>, context: Obj<'p>, jinja_env: Option<Obj<'p>>) -> PyResult<()> {
    let py = s.py();
    let env = match jinja_env {
        Some(e) if e.is_truthy()? => e,
        _ => s.call_method0("get_template_env")?,
    };
    let resolved = s.call_method1("_expand_mapped_kwargs", (&context,))?;
    let task = s.call_method1("unmap", (resolved.get_item(0)?,))?;
    sym(
        py,
        "airflow.sdk.execution_time.context",
        "context_update_for_unmapped",
    )?
    .call1((&context, &task))?;
    let args = [
        ("parent", task.clone()),
        ("template_fields", s.getattr("template_fields")?),
        ("context", context),
        ("jinja_env", env),
        ("seen_oids", resolved.get_item(1)?),
    ]
    .into_py_dict(py)?;
    task.call_method("_do_render_template_fields", (), Some(&args))?;
    Ok(())
}

#[pyfunction(signature=(s,*,context))]
fn trigger<'p>(s: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = s.py();
    let base = s.getattr("start_trigger_args")?;
    if !base.is_truthy()? {
        return Ok(py.None().into_bound(py));
    }
    let mapped = s
        .call_method1("_expand_mapped_kwargs", (context,))?
        .get_item(0)?;
    let partial = s.getattr("partial_kwargs")?;
    if s.getattr("_disallow_kwargs_override")?.is_truthy()? {
        prevent_duplicates(partial.clone(), mapped.clone(), DUPLICATE)?;
    }
    let args = PyDict::new(py);
    for k in ["trigger_cls", "next_method"] {
        args.set_item(k, base.getattr(k)?)?;
    }
    for (key, attr) in [
        ("trigger_kwargs", "trigger_kwargs"),
        ("next_kwargs", "next_kwargs"),
        ("trigger_timeout", "timeout"),
    ] {
        let default = partial.call_method1("get", (key, base.getattr(attr)?))?;
        args.set_item(attr, mapped.call_method1("get", (key, default))?)?;
    }
    sym(py, "airflow.triggers.base", "StartTriggerArgs")?.call((), Some(&args))
}

#[pyfunction]
fn validate_mapping_kwargs(op: Obj<'_>, func: &str, value: Dict<'_>) -> PyResult<()> {
    let unknown = value.copy()?;
    let py = op.py();
    for base in op.call_method0("mro")?.try_iter()? {
        let init = base?.getattr("__init__")?;
        if !init.hasattr("_BaseOperatorMeta__param_names")? {
            continue;
        }
        for name in init.getattr("_BaseOperatorMeta__param_names")?.try_iter()? {
            let name = name?;
            if let Some(v) = unknown.get_item(&name)? {
                unknown.del_item(&name)?;
                if func == "expand"
                    && !v.is(&sym(py, "airflow.sdk.definitions.param", "NOTSET")?)
                    && !is_mappable(&v)?
                {
                    return Err(PyValueError::new_err(format!(
                        "{}.expand() got an unexpected type {} for keyword argument {name}",
                        op.getattr("__name__")?,
                        v.get_type().name()?.repr()?
                    )));
                }
            }
        }
        if unknown.is_empty() {
            return Ok(());
        }
    }
    let names = unknown
        .keys()
        .iter()
        .map(|k| Ok(k.repr()?.to_string()))
        .collect::<PyResult<Vec<_>>>()?;
    let msg = if names.len() == 1 {
        "an unexpected keyword argument"
    } else {
        "unexpected keyword arguments"
    };
    Err(PyTypeError::new_err(format!(
        "{}.{func}() got {msg} {}",
        op.getattr("__name__")?,
        names.join(", ")
    )))
}

#[pyfunction]
fn is_mappable_value(value: Obj<'_>) -> PyResult<bool> {
    let py = value.py();
    Ok((value.is_instance_of::<PyDict>()
        || value.is_instance(&sym(py, "collections.abc", "Sequence")?)?)
        && !value.is_instance_of::<PyString>()
        && !value.is_instance_of::<PyBytes>()
        && !value.is_instance_of::<PyByteArray>())
}

#[pyfunction]
fn _is_container(mut obj: Obj<'_>) -> PyResult<bool> {
    if let Ok(keys) = obj.cast::<super::variable::VariableKeys>() {
        obj = keys.get().resolve(obj.py())?;
    }
    Ok(!obj.is_instance_of::<PyString>() && obj.hasattr("__iter__")?)
}

#[pyfunction]
fn ensure_xcomarg_return_value(arg: Obj<'_>) -> PyResult<()> {
    let py = arg.py();
    if arg.is_instance(&xcom(py)?)? {
        let expected = sym(py, "airflow.sdk.bases.xcom", "BaseXCom")?.getattr("XCOM_RETURN_KEY")?;
        for pair in arg.call_method0("iter_references")?.try_iter()? {
            let pair = pair?;
            let key = pair.get_item(1)?;
            if !key.eq(&expected)? {
                return Err(PyValueError::new_err(format!(
                    "cannot map over XCom with custom key {} from {}",
                    key.repr()?,
                    pair.get_item(0)?
                )));
            }
        }
    } else if _is_container(arg.clone())? {
        let values = if arg.is_instance(&sym(py, "collections.abc", "Mapping")?)? {
            arg.call_method0("values")?
        } else {
            arg
        };
        for v in values.try_iter()? {
            ensure_xcomarg_return_value(v?)?;
        }
    }
    Ok(())
}

#[pyfunction(signature=(kwargs1,kwargs2,*,fail_reason))]
fn prevent_duplicates(kwargs1: Obj<'_>, kwargs2: Obj<'_>, fail_reason: &str) -> PyResult<()> {
    let mut keys = sym(kwargs1.py(), "builtins", "set")?
        .call1((kwargs1,))?
        .call_method1("intersection", (kwargs2,))?
        .try_iter()?
        .map(|k| k?.extract::<String>())
        .collect::<PyResult<Vec<_>>>()?;
    if keys.is_empty() {
        return Ok(());
    }
    keys.sort();
    let suffix = if keys.len() == 1 { "" } else { "s" };
    Err(PyTypeError::new_err(format!(
        "{fail_reason} argument{suffix}: {}",
        keys.join(", ")
    )))
}

#[pyfunction]
fn validate_partial(s: Obj<'_>) -> PyResult<()> {
    validate_mapping_kwargs(
        s.getattr("operator_class")?,
        "partial",
        s.getattr("kwargs")?.cast_into()?,
    )
}
#[pyfunction]
fn partial_repr(s: Obj<'_>) -> PyResult<String> {
    let args = s
        .getattr("kwargs")?
        .cast::<PyDict>()?
        .iter()
        .map(|(k, v)| Ok(format!("{k}={}", v.repr()?)))
        .collect::<PyResult<Vec<_>>>()?;
    Ok(format!(
        "{}.partial({})",
        s.getattr("operator_class")?.getattr("__name__")?,
        args.join(", ")
    ))
}
#[pyfunction]
fn warn_unused(s: Obj<'_>) -> PyResult<()> {
    if s.hasattr("_expand_called")? && !s.getattr("_expand_called")?.is_truthy()? {
        let id = match s.getattr("kwargs")?.cast::<PyDict>()?.get_item("task_id")? {
            Some(id) => id.repr()?.to_string(),
            None => format!("at {:p}", s.as_ptr()),
        };
        s.py()
            .import("warnings")?
            .call_method1("warn", (format!("Task {id} was never mapped!"),))?;
    }
    Ok(())
}
#[pyfunction(signature=(s,/,**mapped_kwargs))]
fn expand<'p>(s: Obj<'p>, mapped_kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let args = mapped_kwargs
        .filter(|v| !v.is_empty())
        .ok_or_else(|| PyTypeError::new_err("no arguments to expand against"))?;
    validate_mapping_kwargs(s.getattr("operator_class")?, "expand", args.clone())?;
    prevent_duplicates(s.getattr("kwargs")?, args.clone().into_any(), DUPLICATE)?;
    let input = mapping_input(args.into_any(), false)?;
    build(s, input, false)
}
#[pyfunction(signature=(s,kwargs,*,strict=true))]
fn expand_kwargs<'p>(s: Obj<'p>, kwargs: Obj<'p>, strict: bool) -> PyResult<Obj<'p>> {
    crate::compat::python::sdk::bases::decorator::validate_expand_kwargs(&kwargs)?;
    let input = mapping_input(kwargs, true)?;
    build(s, input, strict)
}

#[pyfunction(signature=(s,expand_input,*,strict))]
fn build<'p>(s: Obj<'p>, expand_input: Obj<'p>, strict: bool) -> PyResult<Obj<'p>> {
    let py = s.py();
    s.setattr("_expand_called", true)?;
    ensure_xcomarg_return_value(expand_input.getattr("value")?)?;
    let class = s.getattr("operator_class")?;
    let opts = s.getattr("kwargs")?.cast_into::<PyDict>()?.copy()?;
    let args = PyDict::new(py);
    for k in IDENTITY {
        args.set_item(k, opts.call_method1("pop", (k, py.None()))?)?;
    }
    for k in [
        "operator_extra_links",
        "template_ext",
        "template_fields",
        "template_fields_renderers",
        "ui_color",
        "ui_fgcolor",
        "is_stub",
    ] {
        args.set_item(k, class.getattr(k)?)?;
    }
    for (k, module, name) in [
        (
            "is_empty",
            "airflow.providers.standard.operators.empty",
            "EmptyOperator",
        ),
        ("is_sensor", "airflow.sdk", "BaseSensorOperator"),
        (
            "can_skip_downstream",
            "airflow.sdk.bases.skipmixin",
            "SkipMixin",
        ),
    ] {
        if expand_input.is_instance_of::<MappingInput>() {
            args.set_item(k, class.getattr(format!("_{k}"))?)?;
        } else {
            args.set_item(
                k,
                sym(py, "builtins", "issubclass")?.call1((&class, sym(py, module, name)?))?,
            )?;
        }
    }
    let getattr = sym(py, "builtins", "getattr")?;
    for (k, default) in [
        ("start_trigger_args", py.None()),
        (
            "start_from_trigger",
            false.into_pyobject(py)?.to_owned().into_any().unbind(),
        ),
    ] {
        args.set_item(
            k,
            match opts.get_item(k)? {
                Some(v) => v,
                None => getattr.call1((&class, k, default))?,
            },
        )?;
    }
    args.set_item("task_module", class.getattr("__module__")?)?;
    args.set_item("task_type", class.getattr("__name__")?)?;
    args.set_item(
        "operator_name",
        getattr.call1((&class, "custom_operator_name", class.getattr("__name__")?))?,
    )?;
    args.set_item("params", s.getattr("params")?)?;
    args.set_item("operator_class", class)?;
    args.set_item("partial_kwargs", opts)?;
    args.set_item("expand_input", expand_input)?;
    args.set_item("expand_input_attr", "expand_input")?;
    args.set_item("disallow_kwargs_override", strict)?;
    sym(py, MODULE_PATH, "MappedOperator")?.call((), Some(&args))
}

#[pyfunction]
fn read<'p>(key: &str, s: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = s.py();
    match key {
        "operator_name" => return s.getattr("_operator_name"),
        "roots" | "leaves" => return Ok(PyList::new(py, [s])?.into_any()),
        "output" => return xcom(py)?.call((), Some(&[("operator", s)].into_py_dict(py)?)),
        _ => {}
    }
    if let Some(name) = key.strip_prefix("has_") {
        return Ok(s
            .getattr(name)?
            .is_truthy()?
            .into_pyobject(py)?
            .to_owned()
            .into_any());
    }
    let opts = s.getattr("partial_kwargs")?;
    let value = match opts.cast::<PyDict>()?.get_item(key)? {
        Some(v) => v,
        None => match key {
            "email_on_retry" | "email_on_failure" => true.into_pyobject(py)?.to_owned().into_any(),
            "inlets" | "outlets" => PyList::empty(py).into_any(),
            "executor_config" => PyDict::new(py).into_any(),
            "retry_exponential_backoff" => 0_i32.into_pyobject(py)?.into_any(),
            "pool" => sym(py, OPERATOR, "DEFAULT_POOL_NAME")?,
            "owner"
            | "trigger_rule"
            | "ignore_first_depends_on_past"
            | "wait_for_past_depends_before_skipping"
            | "retries"
            | "queue"
            | "pool_slots"
            | "retry_delay"
            | "priority_weight"
            | "weight_rule"
            | "executor" => sym(
                py,
                OPERATOR,
                &format!("DEFAULT_{}", key.to_ascii_uppercase()),
            )?,
            _ => py.None().into_bound(py),
        },
    };
    match key {
        "task_display_name" if !value.is_truthy()? => s.getattr("task_id"),
        "is_setup"
        | "is_teardown"
        | "depends_on_past"
        | "ignore_first_depends_on_past"
        | "wait_for_past_depends_before_skipping"
        | "wait_for_downstream"
        | "allow_nested_operators" => {
            Ok(value.is_truthy()?.into_pyobject(py)?.to_owned().into_any())
        }
        "retry_exponential_backoff" if value.is(&true.into_pyobject(py)?) => {
            Ok(2.0_f64.into_pyobject(py)?.into_any())
        }
        "retry_exponential_backoff" => sym(py, "builtins", "float")?.call1((value,)),
        _ if key.ends_with("_callback") && !value.is_truthy()? => Ok(PyList::empty(py).into_any()),
        _ => Ok(value),
    }
}

#[pyfunction]
fn write(key: &str, s: Obj<'_>, value: Obj<'_>) -> PyResult<()> {
    s.getattr("partial_kwargs")?.set_item(key, value)
}

fn install<'p>(m: &Bound<'p, PyModule>, ns: &Dict<'p>) -> PyResult<()> {
    let py = m.py();
    let partial = sym(py, "functools", "partial")?;
    let prop = sym(py, "builtins", "property")?;
    let getter = wrap_pyfunction!(read, m)?;
    let setter = wrap_pyfunction!(write, m)?;
    for key in [
        "operator_name",
        "roots",
        "leaves",
        "output",
        "task_display_name",
        "email",
        "email_on_failure",
        "email_on_retry",
        "resources",
        "has_on_execute_callback",
        "has_on_failure_callback",
        "has_on_retry_callback",
        "has_on_success_callback",
        "has_on_skipped_callback",
        "has_retry_policy",
        "run_as_user",
        "executor",
        "executor_config",
        "doc",
        "doc_md",
        "doc_json",
        "doc_yaml",
        "doc_rst",
        "allow_nested_operators",
    ] {
        ns.set_item(key, prop.call1((partial.call1((&getter, key))?,))?)?;
    }
    for key in [
        "owner",
        "map_index_template",
        "trigger_rule",
        "is_setup",
        "is_teardown",
        "depends_on_past",
        "ignore_first_depends_on_past",
        "wait_for_past_depends_before_skipping",
        "wait_for_downstream",
        "retries",
        "queue",
        "pool",
        "pool_slots",
        "execution_timeout",
        "max_retry_delay",
        "retry_delay",
        "retry_exponential_backoff",
        "retry_policy",
        "priority_weight",
        "weight_rule",
        "max_active_tis_per_dag",
        "max_active_tis_per_dagrun",
        "on_execute_callback",
        "on_failure_callback",
        "on_retry_callback",
        "on_success_callback",
        "on_skipped_callback",
        "inlets",
        "outlets",
        "render_template_as_native_obj",
    ] {
        ns.set_item(
            key,
            prop.call1((
                partial.call1((&getter, key))?,
                partial.call1((&setter, key))?,
            ))?,
        )?;
    }
    Ok(())
}
