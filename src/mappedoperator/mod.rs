use pyo3::{
    exceptions::{PyTypeError, PyValueError},
    prelude::*,
    sync::PyOnceLock,
    types::{IntoPyDict, PyByteArray, PyBytes, PyDict, PyList, PyString},
};
mod execution;
mod partial;
mod properties;
use execution::*;
use partial::*;
pub const MODULE_PATH: &str = "airflow.sdk.definitions.mappedoperator";
const INPUT: &str = "airflow.sdk.definitions._internal.expandinput";
const ABSTRACT: &str = "airflow.sdk.definitions._internal.abstractoperator";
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
        sym(
            s.py(),
            "airflow.sdk.api.datamodels._generated",
            "DagAttributeTypes",
        )?
        .getattr("OP")?,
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
    properties::install(m, &ns)?;
    let mapped = class.call1((
        "MappedOperator",
        (sym(py, ABSTRACT, "AbstractOperator")?,),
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
            m.add_function(wrap_pyfunction!(validate_mapping_kwargs, &m)?)?;
            m.add_function(wrap_pyfunction!(is_mappable_value, &m)?)?;
            m.add_function(wrap_pyfunction!(_is_container, &m)?)?;
            m.add_function(wrap_pyfunction!(ensure_xcomarg_return_value, &m)?)?;
            m.add_function(wrap_pyfunction!(prevent_duplicates, &m)?)?;
            Ok(m.unbind())
        })?
        .bind(py)
        .clone())
}
