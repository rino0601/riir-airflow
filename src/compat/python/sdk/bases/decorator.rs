use crate::compat::definition_context as scope;
use crate::compat::python::sdk::definitions::{mappedoperator, taskgroup as groups};
use crate::compat::timezone::utc_date;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{IntoPyDict, PyDict, PyList, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.bases.decorator";
const OP: &str = "airflow.sdk.bases.operator";
const MAP: &str = "airflow.sdk.definitions.mappedoperator";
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
        groups::check_result(&op)?;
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
    macro_rules! exports {
                ($($f:ident),*) => {
                    $(m.add_function(wrap_pyfunction!($f, m)?)?;)*
                };
            }
    exports!(
        get_unique_task_id,
        unwrap_partial,
        unwrap_callable,
        is_async_callable,
        determine_kwargs,
        python_task,
        task_decorator_factory,
        is_decorated_task
    );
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
    // DecoratedOperator delegates to the next execute method in the MRO.
    let ns = namespace(py)?;
    ns.set_item("execute", wrap_pyfunction!(python_execute, m)?)?;
    let constructor =
        sym(py, "functools", "partial")?.call1((wrap_pyfunction!(python_init, m)?,))?;
    constructor.setattr("__globals__", m.dict())?;
    constructor.setattr("__name__", "__init__")?;
    ns.set_item("__init__", constructor)?;
    let runner = class("_PythonCallable", sym(py, OP, "BaseOperator")?, ns)?;
    m.add("_PythonCallable", &runner)?;
    let ns = namespace(py)?;
    ns.set_item("custom_operator_name", "@task")?;
    ns.set_item("ui_color", "#ffefeb")?;
    ns.set_item(
        "template_fields",
        ("templates_dict", "op_args", "op_kwargs"),
    )?;
    ns.set_item(
        "template_fields_renderers",
        [
            ("templates_dict", "json"),
            ("op_args", "py"),
            ("op_kwargs", "py"),
        ]
        .into_py_dict(py)?,
    )?;
    m.add(
        "_PythonDecoratedOperator",
        sym(py, "builtins", "type")?.call1((
            "_PythonDecoratedOperator",
            (m.getattr("DecoratedOperator")?, runner),
            ns,
        ))?,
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
            Ok(m.unbind())
        })?
        .bind(py)
        .clone())
}

#[pyfunction]
fn function_signature(s: Obj<'_>) -> PyResult<Obj<'_>> {
    signature(&s.getattr("function")?)
}

#[pyfunction]
fn names(s: Obj<'_>) -> PyResult<Obj<'_>> {
    sym(s.py(), "builtins", "set")?
        .call1((s.getattr("function_signature")?.getattr("parameters")?,))
}

#[pyfunction]
fn validate(s: Obj<'_>, func: &str, kwargs: Dict<'_>) -> PyResult<()> {
    if is_decorated_task(s.clone())? {
        let opts = options(&s)?;
        let ctx = keys(group(&get(&opts, "dag")?, get(&opts, "task_group")?)?)?;
        let reserved = ctx.call_method1("intersection", (&kwargs,))?;
        if !reserved.is_empty()? {
            let mut names = Vec::new();
            for n in reserved.try_iter()? {
                names.push(format!("'{}'", n?));
            }
            return Err(PyValueError::new_err(format!(
                "cannot call {func}() on task context variable{} {}",
                if names.len() > 1 { "s" } else { "" },
                names.join(", ")
            )));
        }
    }
    let params = s.getattr("function_signature")?.getattr("parameters")?;
    for p in params.call_method0("values")?.try_iter()? {
        let p = p?;
        if p.getattr("kind")?.eq(p.getattr("VAR_KEYWORD")?)? {
            return Ok(());
        }
    }
    let mut unknown = Vec::new();
    for (k, v) in kwargs.iter() {
        if !params.contains(&k)? {
            unknown.push(format!("'{k}'"));
        } else if func == "expand" && !mappedoperator::is_mappable(&v)? {
            return Err(PyValueError::new_err(format!(
                "expand() got an unexpected type '{}' for keyword argument '{k}'",
                v.get_type().name()?
            )));
        }
    }
    if !unknown.is_empty() {
        return Err(PyTypeError::new_err(format!(
            "{func}() got {} {}",
            if unknown.len() == 1 {
                "an unexpected keyword argument"
            } else {
                "unexpected keyword arguments"
            },
            unknown.join(", ")
        )));
    }
    Ok(())
}

fn distinct(a: &Obj<'_>, b: &Obj<'_>, reason: &str) -> PyResult<()> {
    sym(a.py(), MAP, "prevent_duplicates")?.call(
        (a, b),
        Some(&[("fail_reason", reason)].into_py_dict(a.py())?),
    )?;
    Ok(())
}

fn evolve<'p>(s: Obj<'p>, opts: Dict<'p>) -> PyResult<Obj<'p>> {
    let py = s.py();
    sym(py, "attr", "evolve")?.call((s,), Some(&[("kwargs", opts)].into_py_dict(py)?))
}

#[pyfunction(signature=(s,/,**kwargs))]
fn partial<'p>(s: Obj<'p>, kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let kw = kwargs.unwrap_or_else(|| PyDict::new(s.py()));
    validate(s.clone(), "partial", kw.clone())?;
    let opts = options(&s)?;
    if let Some(old) = opts.get_item("op_kwargs")? {
        distinct(&old, &kw, "duplicate partial")?;
        kw.call_method1("update", (old,))?;
    }
    opts.set_item("op_kwargs", kw)?;
    evolve(s, opts)
}

#[pyfunction(signature=(s,/,**kwargs))]
fn override_task<'p>(s: Obj<'p>, kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let opts = options(&s)?;
    if let Some(kw) = kwargs {
        opts.call_method1("update", (kw,))?;
    }
    evolve(s, opts)
}

fn check_trigger(s: &Obj<'_>, values: &Obj<'_>, method: &str) -> PyResult<()> {
    if !get(&s.getattr("kwargs")?, "trigger_rule")?.eq(sym(
        s.py(),
        "airflow.sdk",
        "TriggerRule",
    )?
    .getattr("ALWAYS")?)?
    {
        return Ok(());
    }
    let references =
        sym(s.py(), XCOM, "XComArg")?.call_method1("iter_xcom_references", (values,))?;
    if references.try_iter()?.next().transpose()?.is_some() {
        return Err(PyValueError::new_err(format!(
            "Task-generated mapping within a task using '{method}' is not allowed with trigger rule 'always'."
        )));
    }
    Ok(())
}

#[pyfunction(signature=(s,/,**map_kwargs))]
fn expand<'p>(s: Obj<'p>, map_kwargs: Option<Dict<'p>>) -> PyResult<Obj<'p>> {
    let py = s.py();
    let kw = map_kwargs.unwrap_or_else(|| PyDict::new(py));
    if kw.is_empty() {
        return Err(PyTypeError::new_err("no arguments to expand against"));
    }
    check_trigger(&s, &kw, "expand")?;
    validate(s.clone(), "expand", kw.clone())?;
    let opts = options(&s)?;
    if let Some(bound) = opts.get_item("op_kwargs")? {
        distinct(&bound, &kw, "mapping already partial")?;
    }
    mapped(
        &s,
        opts,
        mappedoperator::mapping_input(kw.into_any(), false)?,
        false,
    )
}

pub(crate) fn validate_expand_kwargs(kwargs: &Obj<'_>) -> PyResult<()> {
    let py = kwargs.py();
    let xcom = sym(py, XCOM, "XComArg")?;
    let type_name = kwargs.get_type().name()?;
    let invalid =
        || PyTypeError::new_err(format!("expected XComArg or list[dict], not {type_name}"));
    if !kwargs.is_instance(&xcom)? {
        if !kwargs.is_instance(&sym(py, "collections.abc", "Sequence")?)? {
            return Err(invalid());
        }
        for row in kwargs.try_iter()? {
            let row = row?;
            if !row.is_instance(&xcom)? {
                if !row.is_instance(&sym(py, "collections.abc", "Mapping")?)? {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}

#[pyfunction(signature=(s,kwargs,*,strict=true))]
fn expand_kwargs<'p>(s: Obj<'p>, kwargs: Obj<'p>, strict: bool) -> PyResult<Obj<'p>> {
    validate_expand_kwargs(&kwargs)?;
    check_trigger(&s, &kwargs, "expand_kwargs")?;
    mapped(
        &s,
        options(&s)?,
        mappedoperator::mapping_input(kwargs, true)?,
        strict,
    )
}

fn pop<'p>(d: &Dict<'p>, key: &str) -> PyResult<Obj<'p>> {
    d.call_method1("pop", (key, d.py().None()))
}

fn mapped<'p>(s: &Obj<'p>, opts: Dict<'p>, input: Obj<'p>, strict: bool) -> PyResult<Obj<'p>> {
    teardown(s, &opts)?;
    let py = s.py();
    sym(py, MAP, "ensure_xcomarg_return_value")?.call1((input.getattr("value")?,))?;
    let mut dag = pop(&opts, "dag")?;
    if !dag.is_truthy()? {
        dag = scope::current_dag(py);
    }
    let g = group(&dag, pop(&opts, "task_group")?)?;
    let args = PyDict::new(py);
    args.set_item("dag", &dag)?;
    args.set_item("task_group", &g)?;
    let merge = args.copy()?;
    merge.set_item("task_params", pop(&opts, "params")?)?;
    merge.set_item("task_default_args", pop(&opts, "default_args")?)?;
    let defaults = sym(py, OP, "get_merged_defaults")?.call((), Some(&merge))?;
    args.set_item("params", defaults.get_item(1)?)?;
    // Only BaseOperator parameters may flow from DAG defaults into mapped tasks.
    let partial = PyDict::new(py);
    for k in ["is_setup", "is_teardown", "on_failure_fail_dagrun"] {
        partial.set_item(k, s.getattr(k)?)?;
    }
    let params = signature(&sym(py, OP, "BaseOperator")?)?.getattr("parameters")?;
    for (k, v) in defaults.get_item(0)?.cast::<PyDict>()?.iter() {
        if params.contains(&k)?
            && !matches!(
                k.extract::<String>()?.as_str(),
                "default_args"
                    | "kwargs"
                    | "do_xcom_push"
                    | "multiple_outputs"
                    | "params"
                    | "task_concurrency"
            )
        {
            partial.set_item(k, v)?;
        }
    }
    partial.call_method1("update", (opts,))?;
    let mut id = get_unique_task_id(
        py,
        pop(&partial, "task_id")?.extract()?,
        dag.extract()?,
        g.extract()?,
    )?;
    if g.is_truthy()? {
        id = g.call_method1("child_id", (id,))?.extract()?;
    }
    args.set_item("task_id", &id)?;
    if get(&partial, "wait_for_downstream")?.is_truthy()? {
        partial.set_item("depends_on_past", true)?;
    }
    let default_zone = sym(py, OP, "_default_timezone")?;
    for k in ["start_date", "end_date"] {
        args.set_item(k, utc_date(pop(&partial, k)?, &default_zone)?)?;
    }
    if let Some(n) = partial.get_item("pool_slots")?
        && n.lt(1)?
    {
        return Err(PyValueError::new_err(format!(
            "pool slots for {id} cannot be less than 1"
        )));
    }
    for (k, convert) in [
        ("retries", "parse_retries"),
        ("retry_delay", "coerce_timedelta"),
        ("max_retry_delay", "coerce_timedelta"),
        ("resources", "coerce_resources"),
    ] {
        if let Some(v) = partial.get_item(k)?
            && !v.is(&sym(py, "airflow.sdk.definitions.param", "NOTSET")?)
        {
            partial.set_item(k, sym(py, OP, convert)?.call1((v,))?)?;
        }
    }
    for k in ["executor_config", "op_kwargs"] {
        partial.call_method1("setdefault", (k, PyDict::new(py)))?;
    }
    partial.call_method1("setdefault", ("op_args", PyList::empty(py)))?;
    let cls = s.getattr("operator_class")?;
    for k in [
        "operator_extra_links",
        "template_ext",
        "template_fields",
        "template_fields_renderers",
        "ui_color",
        "ui_fgcolor",
        "is_stub",
        "start_trigger_args",
        "start_from_trigger",
    ] {
        args.set_item(k, cls.getattr(k)?)?;
    }
    for (k, src) in [
        ("is_sensor", "_is_sensor"),
        ("can_skip_downstream", "_can_skip_downstream"),
        ("task_module", "__module__"),
        ("task_type", "__name__"),
    ] {
        args.set_item(k, cls.getattr(src)?)?;
    }
    args.set_item(
        "operator_name",
        cls.getattr("custom_operator_name")
            .or_else(|_| cls.getattr("__name__"))?,
    )?;
    args.set_item("operator_class", cls)?;
    args.set_item("partial_kwargs", partial)?;
    // TaskFlow expands function arguments, leaving classic operator expansion empty.
    args.set_item(
        "expand_input",
        mappedoperator::mapping_input(PyDict::new(py).into_any(), false)?,
    )?;
    args.set_item("is_empty", false)?;
    args.set_item("multiple_outputs", s.getattr("multiple_outputs")?)?;
    args.set_item("python_callable", s.getattr("function")?)?;
    args.set_item("op_kwargs_expand_input", input)?;
    args.set_item("expand_input_attr", "op_kwargs_expand_input")?;
    args.set_item("disallow_kwargs_override", strict)?;
    args.set_item("returns_dag_result", s.getattr("returns_dag_result")?)?;
    result(
        s,
        local(py, "DecoratedMappedOperator")?.call((), Some(&args))?,
    )
}

#[pyfunction]
fn resolve<'p>(s: Obj<'p>, context: Obj<'p>) -> PyResult<(Dict<'p>, Obj<'p>)> {
    if s.getattr("expand_input")?.getattr("value")?.is_truthy()? {
        return Err(pyo3::exceptions::PyAssertionError::new_err(
            "unexpected expand_input",
        ));
    }
    let data =
        parent(&s, "DecoratedMappedOperator")?.call_method1("_expand_mapped_kwargs", (context,))?;
    Ok((
        [("op_kwargs", data.get_item(0)?)].into_py_dict(s.py())?,
        data.get_item(1)?,
    ))
}

#[pyfunction(signature=(s,mapped_kwargs,*,strict))]
fn unmap<'p>(s: Obj<'p>, mapped_kwargs: Obj<'p>, strict: bool) -> PyResult<Obj<'p>> {
    let old = s.getattr("partial_kwargs")?.get_item("op_kwargs")?;
    let new = mapped_kwargs.get_item("op_kwargs")?;
    if strict {
        distinct(&old, &new, "mapping already partial")?;
    }
    let merged = sym(s.py(), "builtins", "dict")?.call1((old,))?;
    merged.call_method1("update", (new,))?;
    let kw = [
        ("op_kwargs", merged),
        ("python_callable", s.getattr("python_callable")?),
        ("multiple_outputs", s.getattr("multiple_outputs")?),
    ]
    .into_py_dict(s.py())?;
    parent(&s, "DecoratedMappedOperator")?.call_method(
        "_get_unmap_kwargs",
        (kw,),
        Some(&[("strict", false)].into_py_dict(s.py())?),
    )
}

fn group<'p>(dag: &Obj<'p>, group: Obj<'p>) -> PyResult<Obj<'p>> {
    if group.is_truthy()? {
        Ok(group)
    } else {
        scope::current_group(dag.py(), Some(dag))
    }
}

fn keys(g: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = g.py();
    let keys =
        sym(py, "airflow.sdk.definitions.context", "KNOWN_CONTEXT_KEYS")?.call_method0("copy")?;
    if groups::loop_id(g)?.is_some() {
        return keys.call_method1("union", (("loop",),));
    }
    Ok(keys)
}

fn core(id: &str) -> &str {
    match id.rsplit_once("__") {
        Some((base, n)) if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) => base,
        _ => id,
    }
}

#[pyfunction(signature=(task_id,dag=None,task_group=None))]
fn get_unique_task_id(
    py: Python<'_>,
    task_id: String,
    dag: Option<Obj<'_>>,
    task_group: Option<Obj<'_>>,
) -> PyResult<String> {
    let dag = match dag {
        Some(d) => d,
        None => scope::current_dag(py),
    };
    if dag.is_none() {
        return Ok(task_id);
    }
    let g = group(&dag, task_group.unwrap_or_else(|| py.None().into_bound(py)))?;
    let id = if g.is_truthy()? {
        g.call_method1("child_id", (&task_id,))?.extract()?
    } else {
        task_id.clone()
    };
    let ids = dag.getattr("task_ids")?;
    if !ids.contains(&id)? {
        return Ok(task_id);
    }
    let prefix = format!("{}__", core(&id));
    let mut max = 0u64;
    for other in ids.try_iter()? {
        if let Some(n) = other?
            .extract::<String>()?
            .strip_prefix(&prefix)
            .and_then(|n| n.parse::<u64>().ok())
        {
            max = max.max(n);
        }
    }
    Ok(format!(
        "{}__{}",
        core(&task_id),
        max.checked_add(1)
            .ok_or_else(|| PyValueError::new_err("task id suffix overflow"))?
    ))
}

fn bind(
    f: &Obj<'_>,
    args: &Obj<'_>,
    kwargs: &Obj<'_>,
    ctx: &Obj<'_>,
    partial: bool,
) -> PyResult<()> {
    let py = f.py();
    let sig = signature(f)?;
    let params = PyList::empty(py);
    let mut required = Vec::new();
    let mut defaulted = false;
    for p in sig
        .getattr("parameters")?
        .call_method0("values")?
        .try_iter()?
    {
        let p = p?;
        let name = p.getattr("name")?.extract::<String>()?;
        let kind = p.getattr("kind")?;
        let positional = kind.lt(p.getattr("VAR_POSITIONAL")?)?;
        let default = p.getattr("default")?;
        let empty = default.is(&p.getattr("empty")?);
        if ctx.contains(&name)? {
            if name == "loop" && !kind.eq(p.getattr("KEYWORD_ONLY")?)? {
                return Err(PyValueError::new_err(
                    "The loop context parameter must be keyword-only",
                ));
            }
            if !empty && !default.is_none() {
                return Err(PyValueError::new_err(format!(
                    "Context key parameter {name} can't have a default other than None"
                )));
            }
        } else if positional && defaulted && empty {
            required.push(name);
        } else {
            defaulted |= positional && !empty;
            params.append(p)?;
            continue;
        }
        defaulted |= positional;
        params.append(p.call_method(
            "replace",
            (),
            Some(&[("default", py.None())].into_py_dict(py)?),
        )?)?;
    }
    let sig = sig.call_method(
        "replace",
        (),
        Some(&[("parameters", params)].into_py_dict(py)?),
    )?;
    let args = sym(py, "builtins", "tuple")?
        .call1((args,))?
        .cast_into::<PyTuple>()?;
    let kwargs = sym(py, "builtins", "dict")?
        .call1((kwargs,))?
        .cast_into::<PyDict>()?;
    let bound = match sig.call_method(
        if partial { "bind_partial" } else { "bind" },
        &args,
        Some(&kwargs),
    ) {
        Ok(b) => b,
        Err(e) => {
            if !args.is_empty()
                && e.to_string().contains("too many positional arguments")
                && f.hasattr("__code__")?
            {
                let mut frame = sym(py, "inspect", "currentframe")?.call0()?;
                while !frame.is_none() {
                    if frame.getattr("f_code")?.is(&f.getattr("__code__")?) {
                        return Err(PyTypeError::new_err(format!(
                            "{}. This can happen when a @task-decorated function shadows another callable and the decorated task object is called like a regular function. Rename the task function or call the original callable instead.",
                            e.value(py)
                        )));
                    }
                    frame = frame.getattr("f_back")?;
                }
            }
            return Err(e);
        }
    };
    if !partial {
        let provided = bound.getattr("arguments")?;
        let mut missing = Vec::new();
        for n in required {
            if !provided.contains(&n)? {
                missing.push(n)
            }
        }
        if !missing.is_empty() {
            missing.sort();
            return Err(PyTypeError::new_err(format!(
                "missing required argument(s): {}",
                missing.join(", ")
            )));
        }
    }
    Ok(())
}

fn parent<'p>(s: &Obj<'p>, class: &str) -> PyResult<Obj<'p>> {
    sym(s.py(), "builtins", "super")?.call1((local(s.py(), class)?, s))
}

#[pyfunction(text_signature="(self, *, python_callable, task_id, op_args=None, op_kwargs=None, kwargs_to_upstream=None, **kwargs)",signature=(slf,*,python_callable,task_id,op_args=None,op_kwargs=None,kwargs_to_upstream=None,**kwargs))]
fn init(
    slf: Obj<'_>,
    python_callable: Obj<'_>,
    mut task_id: String,
    op_args: Option<Obj<'_>>,
    op_kwargs: Option<Obj<'_>>,
    kwargs_to_upstream: Option<Dict<'_>>,
    kwargs: Option<Dict<'_>>,
) -> PyResult<()> {
    let py = slf.py();
    let opts = kwargs.unwrap_or_else(|| PyDict::new(py));
    let dag = get(&opts, "dag")?;
    let g = group(&dag, get(&opts, "task_group")?)?;
    if !slf.hasattr("_BaseOperator__from_mapped")?
        || !slf.getattr("_BaseOperator__from_mapped")?.is_truthy()?
    {
        task_id = get_unique_task_id(py, task_id, dag.extract()?, g.extract()?)?;
    }
    let args = op_args.unwrap_or_else(|| PyList::empty(py).into_any());
    let kw = op_kwargs.unwrap_or_else(|| PyDict::new(py).into_any());
    slf.setattr("python_callable", &python_callable)?;
    bind(
        &python_callable,
        &args,
        &kw,
        &keys(g)?,
        get(&opts, "_airflow_mapped_validation_only")?.is_truthy()?,
    )?;
    slf.setattr("op_args", args)?;
    slf.setattr("op_kwargs", kw)?;
    if let Some(extra) = kwargs_to_upstream {
        opts.call_method1("update", (extra,))?;
    }
    opts.set_item("task_id", task_id)?;
    parent(&slf, "DecoratedOperator")?.call_method("__init__", (), Some(&opts))?;
    Ok(())
}

#[pyfunction(signature=(s,/,*args,**kwargs))]
fn defaults<'p>(
    s: Obj<'p>,
    args: Bound<'p, PyTuple>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<(Bound<'p, PyTuple>, Dict<'p>)> {
    let opts = kwargs.unwrap_or_else(|| PyDict::new(s.py()));
    if let Some(f) = opts.get_item("python_callable")? {
        let defaults = get(&opts, "default_args")?;
        let mut kw = get(&opts, "op_kwargs")?;
        if !kw.is_truthy()? {
            kw = PyDict::new(s.py()).into_any();
        }
        if defaults.is_truthy()? {
            for n in signature(&f)?.getattr("parameters")?.try_iter()? {
                let n = n?;
                if !kw.contains(&n)? && defaults.contains(&n)? {
                    kw.set_item(&n, defaults.get_item(&n)?)?;
                }
            }
        }
        opts.set_item("op_kwargs", kw)?;
    }
    Ok((args, opts))
}

#[pyfunction]
fn asynchronous(s: Obj<'_>) -> PyResult<bool> {
    is_async_callable(s.getattr("python_callable")?)
}

#[pyfunction(signature=(python_callable=None,multiple_outputs=None,**kwargs))]
fn python_task<'p>(
    py: Python<'p>,
    python_callable: Option<Obj<'p>>,
    multiple_outputs: Option<Obj<'p>>,
    kwargs: Option<Dict<'p>>,
) -> PyResult<Obj<'p>> {
    task_decorator_factory(
        python_callable,
        multiple_outputs,
        local(py, "_PythonDecoratedOperator")?,
        kwargs,
    )
}

#[pyfunction(text_signature="(self, *, templates_dict=None, templates_exts=None, show_return_value_in_logs=True, **kwargs)",signature=(s,*,templates_dict=None,templates_exts=None,show_return_value_in_logs=true,**kwargs))]
fn python_init(
    s: Obj<'_>,
    templates_dict: Option<Obj<'_>>,
    templates_exts: Option<Obj<'_>>,
    show_return_value_in_logs: bool,
    kwargs: Option<Dict<'_>>,
) -> PyResult<()> {
    parent(&s, "_PythonCallable")?.call_method("__init__", (), kwargs.as_ref())?;
    s.setattr("templates_dict", templates_dict)?;
    if let Some(exts) = templates_exts {
        s.setattr("template_ext", exts)?;
    }
    s.setattr("show_return_value_in_logs", show_return_value_in_logs)
}

#[pyfunction]
fn python_execute<'p>(s: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    context.call_method1("update", (s.getattr("op_kwargs")?,))?;
    context.set_item("templates_dict", s.getattr("templates_dict")?)?;
    let kwargs = s.call_method1("determine_kwargs", (&context,))?;
    let kwargs = s
        .py()
        .get_type::<PyDict>()
        .call1((kwargs,))?
        .cast_into::<PyDict>()?;
    s.setattr("op_kwargs", &kwargs)?;
    let args = s
        .py()
        .get_type::<PyTuple>()
        .call1((s.getattr("op_args")?,))?
        .cast_into::<PyTuple>()?;
    let py = s.py();
    let callable = s.getattr("python_callable")?;
    let result = callable.call(args, Some(&kwargs))?;
    let inspect = py.import("inspect")?;
    if inspect
        .call_method1("iscoroutine", (&result,))?
        .is_truthy()?
    {
        return py.import("asyncio")?.call_method1("run", (result,));
    }
    if inspect
        .call_method1("isgeneratorfunction", (&callable,))?
        .is_truthy()?
    {
        loop {
            match result.call_method0("__next__") {
                Ok(item) => record_metadata(&context, &item)?,
                Err(e) if e.is_instance_of::<pyo3::exceptions::PyStopIteration>(py) => {
                    return e.value(py).getattr("value");
                }
                Err(e) => return Err(e),
            }
        }
    }
    if inspect
        .call_method1("isasyncgenfunction", (&callable,))?
        .is_truthy()?
    {
        let runner = py.import("asyncio")?.call_method0("Runner")?;
        let values = PyList::empty(py);
        let outcome = (|| loop {
            let next = result.call_method0("__anext__")?;
            let future = py
                .import("asyncio")?
                .call_method1("wait_for", (next, py.None()))?;
            match runner.call_method1("run", (future,)) {
                Ok(item) => {
                    record_metadata(&context, &item)?;
                    values.append(item)?;
                }
                Err(e) if e.is_instance_of::<pyo3::exceptions::PyStopAsyncIteration>(py) => {
                    break Ok(values.into_any());
                }
                Err(e) => break Err(e),
            }
        })();
        runner.call_method0("close")?;
        return outcome;
    }
    Ok(result)
}

fn record_metadata(context: &Obj<'_>, item: &Obj<'_>) -> PyResult<()> {
    let Some(metadata) = item.py().import("airflow.sdk")?.getattr_opt("Metadata")? else {
        return Ok(());
    };
    if item.is_instance(&metadata)? {
        let events = context.get_item("outlet_events")?;
        let asset = item.getattr("asset")?;
        let extra = item.getattr("extra")?;
        events
            .get_item(&asset)?
            .getattr("extra")?
            .call_method1("update", (&extra,))?;
        let alias = item.getattr("alias")?;
        if alias.is_truthy()? {
            events.get_item(alias)?.call_method(
                "add",
                (asset,),
                Some(&[("extra", extra)].into_py_dict(item.py())?),
            )?;
        }
    }
    Ok(())
}

#[pyfunction]
fn execute<'p>(s: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    let py = s.py();
    let asset = sym(py, "airflow.sdk.definitions.asset", "Asset")?;
    for a in sym(py, "itertools", "chain")?
        .call1((
            s.getattr("op_args")?,
            s.getattr("op_kwargs")?.call_method0("values")?,
        ))?
        .try_iter()?
    {
        let a = a?;
        if a.is_instance(&asset)? {
            s.getattr("inlets")?.call_method1("append", (a,))?;
        }
    }
    let out = parent(&s, "DecoratedOperator")?.call_method1("execute", (context,))?;
    s.call_method(
        "_handle_output",
        (),
        Some(&[("return_value", out)].into_py_dict(py)?),
    )
}

#[pyfunction]
fn output<'p>(s: Obj<'p>, return_value: Obj<'p>) -> PyResult<Obj<'p>> {
    let asset = sym(s.py(), "airflow.sdk.definitions.asset", "Asset")?;
    let values = if return_value.is_instance_of::<PyList>() {
        return_value.clone()
    } else {
        PyTuple::new(s.py(), [&return_value])?.into_any()
    };
    for v in values.try_iter()? {
        let v = v?;
        if v.is_instance(&asset)? {
            s.getattr("outlets")?.call_method1("append", (v,))?;
        }
    }
    Ok(return_value)
}

#[pyfunction]
fn context_kwargs<'p>(s: Obj<'p>, context: Obj<'p>) -> PyResult<Obj<'p>> {
    determine_kwargs(
        s.getattr("python_callable")?,
        s.getattr("op_args")?,
        context,
    )
}

#[pyfunction]
fn source(s: Obj<'_>) -> PyResult<Obj<'_>> {
    let py = s.py();
    let raw = sym(py, "inspect", "getsource")?
        .call1((s.getattr("python_callable")?,))?
        .extract::<String>()?;
    let lines = raw
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let text = sym(py, "textwrap", "dedent")?.call1((format!("{lines}\n"),))?;
    let operator = s.getattr("custom_operator_name")?.extract::<String>()?;
    let ast = py.import("ast")?;
    let tree = ast.call_method1("parse", (&text,))?;
    let mut remove = std::collections::BTreeSet::<usize>::new();
    for node in ast.call_method1("walk", (tree,))?.try_iter()? {
        let node = node?;
        if !node.is_instance(&ast.getattr("FunctionDef")?)?
            && !node.is_instance(&ast.getattr("AsyncFunctionDef")?)?
        {
            continue;
        }
        for decorator in node.getattr("decorator_list")?.try_iter()? {
            let mut target = decorator?;
            let line = target.getattr("lineno")?.extract()?;
            while target.is_instance(&ast.getattr("Call")?)? {
                target = target.getattr("func")?;
            }
            let name = ast
                .call_method1("unparse", (target,))?
                .extract::<String>()?;
            if crate::task_source::task_decorator(&name, &operator) {
                remove.insert(line);
            }
        }
    }
    if remove.is_empty() {
        return Ok(text);
    }
    // AST positions omit surrounding parentheses. Keep the full logical line intact.
    let tokenize = py.import("tokenize")?;
    let reader = sym(py, "io", "StringIO")?
        .call1((&text,))?
        .getattr("readline")?;
    let newline = tokenize.getattr("NEWLINE")?;
    let mut start = None;
    let mut lines = text
        .extract::<&str>()?
        .split_inclusive('\n')
        .collect::<Vec<_>>();
    for token in tokenize
        .call_method1("generate_tokens", (reader,))?
        .try_iter()?
    {
        let token = token?;
        if start.is_none() && token.getattr("string")?.eq("@")? {
            start = Some(token.getattr("start")?.get_item(0)?.extract::<usize>()?);
        }
        if token.getattr("type")?.eq(&newline)?
            && let Some(first) = start.take()
        {
            let last = token.getattr("start")?.get_item(0)?.extract::<usize>()?;
            if remove.range(first..=last).next().is_some() {
                lines[first - 1..last].fill("");
            }
        }
    }
    Ok(lines.concat().into_pyobject(py)?.into_any())
}
