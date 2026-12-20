use pyo3::{
    exceptions::{PyTypeError, PyValueError},
    prelude::*,
    sync::PyOnceLock,
    types::{IntoPyDict, PyDict, PyList, PyTuple},
};
mod mapping;
mod operator;
pub(crate) use mapping::validate_expand_kwargs;
use mapping::*;
use operator::*;
pub const MODULE_PATH: &str = "airflow.sdk.bases.decorator";
const OP: &str = "airflow.sdk.bases.operator";
const MAP: &str = "airflow.sdk.definitions.mappedoperator";
const INPUT: &str = "airflow.sdk.definitions._internal.expandinput";
const CTX: &str = "airflow.sdk.definitions._internal.contextmanager";
const LOOP: &str = "airflow.sdk.definitions._internal.loop";
const XCOM: &str = "airflow.sdk.definitions.xcom_arg";
type Obj<'p> = Bound<'p, PyAny>;
type Dict<'p> = Bound<'p, PyDict>;
fn sym<'p>(py: Python<'p>, module: &str, name: &str) -> PyResult<Obj<'p>> {
    py.import(module)?.getattr(name)
}

fn local<'p>(py: Python<'p>, name: &str) -> PyResult<Obj<'p>> {
    sym(py, MODULE_PATH, name)
}

fn get<'p>(o: &Obj<'p>, key: &str) -> PyResult<Obj<'p>> {
    o.call_method1("get", (key,))
}

fn options<'p>(s: &Obj<'p>) -> PyResult<Dict<'p>> {
    s.getattr("kwargs")?.cast_into::<PyDict>()?.copy()
}

fn signature<'p>(f: &Obj<'p>) -> PyResult<Obj<'p>> {
    sym(f.py(), "inspect", "signature")?.call1((f,))
}

#[pyfunction]
fn unwrap_partial(mut r#fn: Obj<'_>) -> PyResult<Obj<'_>> {
    let partial = sym(r#fn.py(), "functools", "partial")?;
    while r#fn.is_instance(&partial)? {
        r#fn = r#fn.getattr("func")?;
    }
    Ok(r#fn)
}

#[pyfunction]
fn unwrap_callable(mut func: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = func.py();
    if func.is_instance(&local(py, "_TaskDecorator")?)?
        || func.is_instance(&sym(py, MAP, "OperatorPartial")?)?
    {
        func = func
            .getattr("function")
            .or_else(|_| func.getattr("_func"))
            .unwrap_or(func);
    }
    let f = unwrap_partial(func)?;
    Ok(sym(py, "inspect", "unwrap")?.call1((&f,)).unwrap_or(f))
}

#[pyfunction]
fn is_async_callable(func: Obj<'_>) -> PyResult<bool> {
    let f = unwrap_callable(func)?;
    let inspect = f.py().import("inspect")?;
    if !f.is_callable() {
        return Ok(false);
    }
    if inspect
        .call_method1("iscoroutinefunction", (&f,))?
        .is_truthy()?
    {
        return Ok(true);
    }
    if inspect.call_method1("isfunction", (&f,))?.is_truthy()? {
        return Ok(false);
    }
    let call = f.get_type().getattr("__call__")?;
    let call = inspect.call_method1("unwrap", (&call,)).unwrap_or(call);
    inspect
        .call_method1("iscoroutinefunction", (call,))?
        .is_truthy()
}

#[pyfunction]
fn is_decorated_task(f: Obj<'_>) -> PyResult<bool> {
    Ok(f.hasattr("_airflow_is_task_decorator")?
        && f.getattr("_airflow_is_task_decorator")?.is_truthy()?)
}

#[pyfunction]
fn determine_kwargs<'p>(func: Obj<'p>, args: Obj<'p>, kwargs: Obj<'p>) -> PyResult<Obj<'p>> {
    let filtered = PyDict::new(func.py());
    let mut wildcard = false;
    for (i, p) in signature(&func)?
        .getattr("parameters")?
        .call_method0("values")?
        .try_iter()?
        .enumerate()
    {
        let p = p?;
        let n = p.getattr("name")?;
        let kind = p.getattr("kind")?;
        wildcard |= kind.eq(p.getattr("VAR_KEYWORD")?)?;
        if kwargs.contains(&n)? {
            if i < args.len()? && kind.lt(p.getattr("KEYWORD_ONLY")?)? {
                return Err(PyValueError::new_err(format!(
                    "The key '{n}' in args is a part of kwargs and therefore reserved."
                )));
            }
            filtered.set_item(&n, kwargs.get_item(&n)?)?;
        }
    }
    Ok(if wildcard {
        kwargs
    } else {
        filtered.into_any()
    })
}

#[pyfunction]
fn determine<'p>(cls: Obj<'p>, func: Obj<'p>, args: Obj<'p>, kwargs: Obj<'p>) -> PyResult<Obj<'p>> {
    cls.call1((determine_kwargs(func, args, kwargs)?,))
}

#[pyfunction]
fn unpacking(s: Obj<'_>) -> PyResult<Obj<'_>> {
    s.getattr("kwargs")
}

#[pyfunction(signature=(python_callable=None,*,multiple_outputs=None,decorated_operator_class,**kwargs))]
fn task_decorator_factory<'p>(
    python_callable: Option<Obj<'p>>,
    multiple_outputs: Option<Obj<'p>>,
    decorated_operator_class: Obj<'p>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<Obj<'p>> {
    let py = decorated_operator_class.py();
    let opts = PyDict::new(py);
    opts.set_item("operator_class", decorated_operator_class)?;
    opts.set_item("kwargs", kwargs.unwrap_or_else(|| PyDict::new(py)))?;
    if let Some(v) = multiple_outputs {
        opts.set_item("multiple_outputs", v)?;
    }
    let cls = local(py, "_TaskDecorator")?;
    if let Some(f) = python_callable {
        if !f.is_callable() {
            return Err(PyTypeError::new_err(
                "No positional arguments allowed while using @task, use named arguments instead",
            ));
        }
        cls.call((f,), Some(&opts))
    } else {
        sym(py, "functools", "partial")?.call1((wrap_pyfunction!(decorate, py)?, opts))
    }
}

#[pyfunction]
fn decorate<'p>(options: Dict<'p>, python_callable: Obj<'p>) -> PyResult<Obj<'p>> {
    local(options.py(), "_TaskDecorator")?.call((python_callable,), Some(&options))
}

#[pyfunction]
fn infer(s: Obj<'_>) -> PyResult<bool> {
    let py = s.py();
    let f = s.getattr("function")?;
    let ann = get(&f.getattr("__annotations__")?, "return")?;
    if ann.is_none() {
        return Ok(false);
    }
    let holder = sym(py, "types", "SimpleNamespace")?.call0()?;
    holder.setattr("__annotations__", [("return", ann)].into_py_dict(py)?)?;
    let hints =
        match sym(py, "typing", "get_type_hints")?.call1((holder, f.getattr("__globals__")?)) {
            Ok(h) => h,
            Err(e)
                if e.is_instance_of::<pyo3::exceptions::PyNameError>(py)
                    || e.is_instance_of::<PyTypeError>(py) =>
            {
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
    let t = hints.get_item("return")?;
    let origin = t.getattr("__origin__").unwrap_or(t);
    Ok(origin.is_instance_of::<pyo3::types::PyType>()
        && sym(py, "builtins", "issubclass")?
            .call1((origin, sym(py, "collections.abc", "Mapping")?))?
            .is_truthy()?)
}

#[pyfunction]
fn post_init(s: Obj<'_>) -> PyResult<()> {
    let py = s.py();
    let f = s.getattr("function")?;
    if s.getattr("function_signature")?
        .getattr("parameters")?
        .contains("self")?
    {
        return Err(PyTypeError::new_err(format!(
            "@{} does not support methods",
            s.getattr("decorator_name")?
        )));
    }
    let opts = s.getattr("kwargs")?;
    opts.call_method1("setdefault", ("task_id", f.getattr("__name__")?))?;
    for (k, t) in sym(py, OP, "BASEOPERATOR_ARGS_EXPECTED_TYPES")?
        .cast::<PyDict>()?
        .iter()
    {
        let v = opts.call_method1("get", (&k,))?;
        if !v.is_none() && !v.is_instance(&t)? {
            return Err(PyTypeError::new_err(format!(
                "Expected '{k}' to be {t}, got {}: {}",
                v.get_type().name()?,
                v.repr()?
            )));
        }
    }
    py.import("functools")?
        .call_method1("update_wrapper", (s, f))?;
    Ok(())
}

fn teardown(s: &Obj<'_>, opts: &Dict<'_>) -> PyResult<()> {
    if s.getattr("is_teardown")?.is_truthy()? {
        if opts.contains("trigger_rule")? {
            return Err(PyValueError::new_err(
                "Trigger rule not configurable for teardown tasks.",
            ));
        }
        opts.set_item(
            "trigger_rule",
            sym(s.py(), "airflow.sdk", "TriggerRule")?.getattr("ALL_DONE_SETUP_SUCCESS")?,
        )?;
    }
    Ok(())
}

fn result<'p>(s: &Obj<'p>, op: Obj<'p>) -> PyResult<Obj<'p>> {
    if s.getattr("returns_dag_result")?.is_truthy()? {
        sym(s.py(), LOOP, "check_dag_result_outside_loop")?.call1((&op,))?;
    }
    sym(s.py(), XCOM, "XComArg")?.call1((op,))
}

#[pyfunction(signature=(s,/,*args,**kwargs))]
fn invoke<'p>(s: Obj<'p>, args: Bound<'p, PyTuple>, kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let py = s.py();
    let opts = options(&s)?;
    teardown(&s, &opts)?;
    let fail = opts.call_method1(
        "pop",
        (
            "on_failure_fail_dagrun",
            s.getattr("on_failure_fail_dagrun")?,
        ),
    )?;
    let f = s.getattr("function")?;
    opts.set_item("python_callable", &f)?;
    opts.set_item("op_args", args)?;
    opts.set_item("op_kwargs", kwargs.unwrap_or_else(|| PyDict::new(py)))?;
    opts.set_item("multiple_outputs", s.getattr("multiple_outputs")?)?;
    let op = s.getattr("operator_class")?.call((), Some(&opts))?;
    for k in ["is_setup", "is_teardown", "returns_dag_result"] {
        op.setattr(k, s.getattr(k)?)?;
    }
    op.setattr("on_failure_fail_dagrun", fail)?;
    let doc = f.getattr("__doc__")?;
    if doc.is_truthy()? {
        let mut documented = false;
        for name in ["doc", "doc_json", "doc_md", "doc_rst", "doc_yaml"] {
            documented |= op.getattr(name)?.is_truthy()?;
        }
        if !documented {
            op.setattr("doc_md", sym(py, "inspect", "cleandoc")?.call1((doc,))?)?;
        }
    }
    result(&s, op)
}

fn namespace(py: Python<'_>) -> PyResult<Dict<'_>> {
    [("__module__", MODULE_PATH)].into_py_dict(py)
}

fn class<'p>(name: &str, base: Obj<'p>, ns: Dict<'p>) -> PyResult<Obj<'p>> {
    let py = base.py();
    sym(py, "builtins", "type")?.call1((name, (base,), ns))
}

#[pyfunction]
fn initialize(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let attr = py.import("attr")?;
    let method = sym(py, "functools", "partialmethod")?;
    let property = sym(py, "builtins", "property")?;
    let cached = sym(py, "functools", "cached_property")?;
    macro_rules! methods {
        ($ns:expr, $($name:literal => $f:ident),* $(,)?) => {
            $($ns.set_item($name, method.call1((wrap_pyfunction!($f, m)?,))?)?;)*
        };
    }
    let ns = namespace(py)?;
    ns.set_item("kwargs", attr.call_method0("ib")?)?;
    ns.set_item(
        "determine",
        sym(py, "builtins", "classmethod")?.call1((wrap_pyfunction!(determine, m)?,))?,
    )?;
    methods!(
        ns,
        "unpacking" => unpacking,
    );
    m.add(
        "KeywordParameters",
        attr.call_method1(
            "define",
            (class(
                "KeywordParameters",
                sym(py, "builtins", "object")?,
                ns,
            )?,),
        )?,
    )?;
    let ns = namespace(py)?;
    ns.set_item("template_fields", ("op_args", "op_kwargs"))?;
    ns.set_item(
        "template_fields_renderers",
        [("op_args", "py"), ("op_kwargs", "py")].into_py_dict(py)?,
    )?;
    ns.set_item("shallow_copy_attrs", ("python_callable",))?;
    // BaseOperatorMeta reads the constructor's globals while installing its defaults wrapper.
    let constructor = sym(py, "functools", "partial")?.call1((wrap_pyfunction!(init, m)?,))?;
    constructor.setattr("__globals__", m.dict())?;
    constructor.setattr("__name__", "__init__")?;
    ns.set_item("__init__", constructor)?;
    ns.set_item("execute", wrap_pyfunction!(execute, m)?)?;
    ns.set_item(
        "is_async",
        property.call1((wrap_pyfunction!(asynchronous, m)?,))?,
    )?;
    methods!(
        ns,
        "_handle_output" => output,
        "_hook_apply_defaults" => defaults,
        "determine_kwargs" => context_kwargs,
        "get_python_source" => source,
    );
    m.add(
        "DecoratedOperator",
        class("DecoratedOperator", sym(py, OP, "BaseOperator")?, ns)?,
    )?;
    let ns = namespace(py)?;
    for k in [
        "multiple_outputs",
        "python_callable",
        "op_kwargs_expand_input",
    ] {
        ns.set_item(k, attr.call_method0("ib")?)?;
    }
    ns.set_item("__hash__", method.call1((sym(py, "builtins", "id")?,))?)?;
    methods!(
        ns,
        "_expand_mapped_kwargs" => resolve,
        "_get_unmap_kwargs" => unmap,
    );
    let mapped = class(
        "DecoratedMappedOperator",
        sym(py, MAP, "MappedOperator")?,
        ns,
    )?;
    m.add(
        "DecoratedMappedOperator",
        attr.call_method(
            "define",
            (mapped,),
            Some(&[("kw_only", true), ("repr", false)].into_py_dict(py)?),
        )?,
    )?;
    let protocol = sym(py, "typing", "Protocol")?;
    let ns = namespace(py)?;
    ns.set_item(
        "function_signature",
        cached.call1((wrap_pyfunction!(function_signature, m)?,))?,
    )?;
    ns.set_item(
        "_mappable_function_argument_names",
        cached.call1((wrap_pyfunction!(names, m)?,))?,
    )?;
    methods!(
        ns,
        "_validate_arg_names" => validate,
    );
    ns.set_item(
        "__annotations__",
        [("function", "Callable")].into_py_dict(py)?,
    )?;
    let factory = class("ExpandableFactory", protocol.clone(), ns)?;
    m.add("ExpandableFactory", &factory)?;
    let ns = namespace(py)?;
    ns.set_item("_airflow_is_task_decorator", true)?;
    ns.set_item(
        "function",
        attr.call_method(
            "ib",
            (),
            Some(
                &[(
                    "validator",
                    attr.getattr("validators")?.call_method0("is_callable")?,
                )]
                .into_py_dict(py)?,
            ),
        )?,
    )?;
    ns.set_item("operator_class", attr.call_method0("ib")?)?;
    let multiple = attr.call_method0("ib")?;
    multiple.call_method1("default", (wrap_pyfunction!(infer, m)?,))?;
    ns.set_item("multiple_outputs", multiple)?;
    ns.set_item(
        "kwargs",
        attr.call_method(
            "ib",
            (),
            Some(&[("factory", sym(py, "builtins", "dict")?)].into_py_dict(py)?),
        )?,
    )?;
    ns.set_item("decorator_name", attr.call_method1("ib", ("task",))?)?;
    for k in [
        "is_setup",
        "is_teardown",
        "returns_dag_result",
        "on_failure_fail_dagrun",
    ] {
        ns.set_item(k, attr.call_method1("ib", (false,))?)?;
    }
    ns.set_item(
        "__wrapped__",
        attr.call_method("ib", (), Some(&[("init", false)].into_py_dict(py)?))?,
    )?;
    methods!(
        ns,
        "__attrs_post_init__" => post_init,
        "__call__" => invoke,
        "partial" => partial,
        "override" => override_task,
        "expand" => expand,
        "expand_kwargs" => expand_kwargs,
    );
    let task = class("_TaskDecorator", factory, ns)?;
    m.add(
        "_TaskDecorator",
        attr.call_method(
            "define",
            (task,),
            Some(&[("slots", false)].into_py_dict(py)?),
        )?,
    )?;
    let typing = py.import("typing")?;
    let params = typing.call_method1("ParamSpec", ("FParams",))?;
    let ret = typing.call_method1("TypeVar", ("FReturn",))?;
    let generic = typing.getattr("Generic")?.get_item((&params, &ret))?;
    let ns = namespace(py)?;
    ns.set_item("__orig_bases__", (&protocol, generic))?;
    ns.set_item(
        "__annotations__",
        [
            ("__call__", "Callable[FParams, XComArg]"),
            ("function", "Callable[FParams, FReturn]"),
        ]
        .into_py_dict(py)?,
    )?;
    ns.set_item(
        "__wrapped__",
        property.call1((sym(py, "operator", "attrgetter")?.call1(("function",))?,))?,
    )?;
    m.add("FParams", params)?;
    m.add("FReturn", ret)?;
    m.add(
        "OperatorSubclass",
        typing.call_method(
            "TypeVar",
            ("OperatorSubclass",),
            Some(&[("bound", "BaseOperator")].into_py_dict(py)?),
        )?,
    )?;
    methods!(
        ns,
        "partial" => partial,
        "override" => override_task,
        "expand" => expand,
        "expand_kwargs" => expand_kwargs,
    );
    m.add("Task", class("Task", protocol.clone(), ns)?)?;
    let ns = namespace(py)?;
    methods!(
        ns,
        "__call__" => invoke,
        "override" => override_task,
    );
    m.add("TaskDecorator", class("TaskDecorator", protocol, ns)?)?;
    Ok(())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();
    Ok(MODULE
        .get_or_try_init(py, || -> PyResult<_> {
            let m = PyModule::new(py, MODULE_PATH)?;
            m.add("_riir_exec_module", wrap_pyfunction!(initialize, &m)?)?;
            macro_rules! exports {
                ($($f:ident),*) => {
                    $(m.add_function(wrap_pyfunction!($f, &m)?)?;)*
                };
            }
            exports!(
                get_unique_task_id,
                unwrap_partial,
                unwrap_callable,
                is_async_callable,
                determine_kwargs,
                task_decorator_factory,
                is_decorated_task
            );
            Ok(m.unbind())
        })?
        .bind(py)
        .clone())
}
