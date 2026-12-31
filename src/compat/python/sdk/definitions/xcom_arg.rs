use super::super::bases::xcom;
use crate::compat::setup_teardown::SetupTeardownContext;
use pyo3::exceptions::{
    PyIndexError, PyKeyError, PyNotImplementedError, PyOverflowError, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PyMapping, PySet, PyString, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.xcom_arg";
static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();
const RETURN_KEY: &str = "return_value";

fn symbol<'py>(py: Python<'py>, module: &str, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import(module)?.getattr(name)
}

fn local<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    symbol(py, MODULE_PATH, name)
}

fn notset(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    symbol(py, super::param::MODULE_PATH, "NOTSET")
}

fn is_set(value: &Bound<'_, PyAny>) -> PyResult<bool> {
    Ok(!value.is_instance(&symbol(value.py(), super::param::MODULE_PATH, "ArgNotSet")?)?)
}

fn attr_or_none<'py>(obj: &Bound<'py, PyAny>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    symbol(obj.py(), "builtins", "getattr")?.call1((obj, name, obj.py().None()))
}

#[pyfunction(signature = (cls, *args, **kwargs))]
fn new_arg<'py>(
    cls: &Bound<'py, PyAny>,
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = cls.py();
    let _ = (args, kwargs);
    let concrete = if cls.is(&local(py, "XComArg")?) {
        local(py, "PlainXComArg")?
    } else {
        cls.clone()
    };
    symbol(py, "builtins", "object")?.call_method1("__new__", (concrete,))
}

#[pyfunction]
fn unsupported(slf: &Bound<'_, PyAny>) -> PyResult<()> {
    let _ = slf;
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction]
fn unsupported_resolve(slf: &Bound<'_, PyAny>, context: &Bound<'_, PyAny>) -> PyResult<()> {
    let _ = context;
    unsupported(slf)
}

fn chain<'py>(items: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    symbol(items.py(), "itertools", "chain")?.call_method1("from_iterable", (items,))
}

#[pyfunction(name = "iter_xcom_references")]
fn iter_xcom_references<'py>(arg: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = arg.py();
    if arg.is_instance(&local(py, "ResolveMixin")?)? {
        return Ok(arg.call_method0("iter_references")?.try_iter()?.into_any());
    }
    let children = if arg.is_instance_of::<PyTuple>()
        || arg.is_instance_of::<PySet>()
        || arg.is_instance_of::<PyList>()
    {
        arg.clone()
    } else if arg.is_instance_of::<PyDict>() {
        arg.call_method0("values")?
    } else if arg.is_instance(&local(py, "DependencyMixin")?)?
        && arg.hasattr("template_fields")?
        && arg.is_instance(&symbol(
            py,
            "airflow.sdk.bases.operator",
            "AbstractOperator",
        )?)?
    {
        let lookup =
            symbol(py, "functools", "partial")?.call1((symbol(py, "builtins", "getattr")?, arg))?;
        symbol(py, "builtins", "map")?.call1((lookup, arg.getattr("template_fields")?))?
    } else {
        return Ok(PyTuple::empty(py).try_iter()?.into_any());
    };
    let visit = local(py, "XComArg")?.getattr("iter_xcom_references")?;
    chain(&symbol(py, "builtins", "map")?.call1((visit, children))?)
}

#[pyfunction]
fn apply_upstream_relationship(op: &Bound<'_, PyAny>, arg: &Bound<'_, PyAny>) -> PyResult<()> {
    for reference in iter_xcom_references(arg)?.try_iter()? {
        op.call_method1("set_upstream", (reference?.get_item(0)?,))?;
    }
    Ok(())
}

fn references<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, pyo3::types::PyIterator>> {
    slf.call_method0("iter_references")?.try_iter()
}

#[pyfunction]
fn endpoints<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyList>> {
    let operators = references(slf)?
        .map(|reference| reference?.get_item(0))
        .collect::<PyResult<Vec<_>>>()?;
    PyList::new(slf.py(), operators)
}

fn set_relationship(
    slf: &Bound<'_, PyAny>,
    method: &str,
    tasks: &Bound<'_, PyAny>,
    edge_modifier: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    for reference in references(slf)? {
        reference?
            .get_item(0)?
            .call_method1(method, (tasks, edge_modifier))?;
    }
    Ok(())
}

#[pyfunction(signature = (slf, task_or_task_list, edge_modifier=None))]
fn set_upstream(
    slf: &Bound<'_, PyAny>,
    task_or_task_list: &Bound<'_, PyAny>,
    edge_modifier: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    set_relationship(slf, "set_upstream", task_or_task_list, edge_modifier)
}

#[pyfunction(signature = (slf, task_or_task_list, edge_modifier=None))]
fn set_downstream(
    slf: &Bound<'_, PyAny>,
    task_or_task_list: &Bound<'_, PyAny>,
    edge_modifier: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    set_relationship(slf, "set_downstream", task_or_task_list, edge_modifier)
}

#[pyfunction]
fn plain_references<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    Ok(
        PyTuple::new(slf.py(), [(slf.getattr("operator")?, slf.getattr("key")?)])?
            .try_iter()?
            .into_any(),
    )
}

#[pyfunction]
fn map_references<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    Ok(slf
        .getattr("arg")?
        .call_method0("iter_references")?
        .try_iter()?
        .into_any())
}

#[pyfunction]
fn combined_references<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let method = symbol(py, "operator", "methodcaller")?.call1(("iter_references",))?;
    chain(&symbol(py, "builtins", "map")?.call1((method, slf.getattr("args")?))?)
}

fn check_return_key(slf: &Bound<'_, PyAny>, message: &str) -> PyResult<()> {
    if slf.is_instance(&local(slf.py(), "PlainXComArg")?)? && !slf.getattr("key")?.eq(RETURN_KEY)? {
        return Err(PyValueError::new_err(message.to_owned()));
    }
    Ok(())
}

#[pyfunction]
fn map<'py>(slf: &Bound<'py, PyAny>, f: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    check_return_key(slf, "cannot map against non-return XCom")?;
    let py = slf.py();
    let cls = local(py, "MapXComArg")?;
    let (arg, callables) = if slf.is_instance(&cls)? {
        (
            slf.getattr("arg")?,
            PyList::new(
                py,
                slf.getattr("callables")?
                    .try_iter()?
                    .collect::<PyResult<Vec<_>>>()?,
            )?,
        )
    } else {
        (slf.clone(), PyList::empty(py))
    };
    callables.append(f)?;
    cls.call1((arg, callables))
}

#[pyfunction(signature = (slf, *others, **kwargs))]
fn zip<'py>(
    slf: &Bound<'py, PyAny>,
    others: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    check_return_key(slf, "cannot map against non-return XCom")?;
    let py = slf.py();
    let args = PyList::new(
        py,
        std::iter::once(slf.clone())
            .chain(others.iter())
            .collect::<Vec<_>>(),
    )?;
    local(py, "ZipXComArg")?.call((args,), kwargs)
}

#[pyfunction(signature = (slf, *others))]
fn concat<'py>(
    slf: &Bound<'py, PyAny>,
    others: &Bound<'py, PyTuple>,
) -> PyResult<Bound<'py, PyAny>> {
    check_return_key(slf, "cannot concatenate non-return XCom")?;
    let py = slf.py();
    let cls = local(py, "ConcatXComArg")?;
    let mut args = if slf.is_instance(&cls)? {
        slf.getattr("args")?
            .try_iter()?
            .collect::<PyResult<Vec<_>>>()?
    } else {
        vec![slf.clone()]
    };
    args.extend(others.iter());
    cls.call1((PyList::new(py, args)?,))
}

#[pyfunction]
fn validate_map(slf: &Bound<'_, PyAny>) -> PyResult<()> {
    let check = symbol(slf.py(), "airflow.sdk.bases.decorator", "is_decorated_task")?;
    for callable in slf.getattr("callables")?.try_iter()? {
        if check.call1((callable?,))?.is_truthy()? {
            return Err(PyValueError::new_err(
                "map() argument must be a plain function, not a @task operator",
            ));
        }
    }
    Ok(())
}

#[pyfunction]
fn plain_getitem<'py>(
    slf: &Bound<'py, PyAny>,
    item: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if !item.is_instance_of::<PyString>() {
        return Err(PyValueError::new_err(format!(
            "XComArg only supports str lookup, received {}",
            item.get_type().name()?
        )));
    }
    local(slf.py(), "PlainXComArg")?.call1((slf.getattr("operator")?, item))
}

#[pyfunction]
fn plain_iter(slf: &Bound<'_, PyAny>) -> PyResult<()> {
    let _ = slf;
    Err(PyTypeError::new_err("'XComArg' object is not iterable"))
}

#[pyfunction]
fn plain_repr(slf: &Bound<'_, PyAny>) -> PyResult<String> {
    let operator = slf.getattr("operator")?.repr()?;
    let key = slf.getattr("key")?;
    if key.eq(RETURN_KEY)? {
        Ok(format!("XComArg({operator})"))
    } else {
        Ok(format!("XComArg({operator}, {})", key.repr()?))
    }
}

#[pyfunction]
fn plain_str(slf: &Bound<'_, PyAny>) -> PyResult<String> {
    let operator = slf.getattr("operator")?;
    let key = slf.getattr("key")?;
    let mut args = format!(
        "task_ids='{}', dag_id='{}'",
        operator.getattr("task_id")?.str()?,
        operator.getattr("dag_id")?.str()?
    );
    if !key.is_none() {
        args.push_str(&format!(", key='{}'", key.str()?));
    }
    Ok(format!("{{{{ task_instance.xcom_pull({args}) }}}}"))
}

#[pyfunction]
fn enter<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let operator = slf.getattr("operator")?;
    if !operator.getattr("is_setup")?.is_truthy()?
        && !operator.getattr("is_teardown")?.is_truthy()?
    {
        return Err(PyErr::from_value(
            symbol(py, "airflow.sdk.exceptions", "AirflowException")?
                .call1(("Only setup/teardown tasks can be used as context managers.",))?,
        ));
    }
    SetupTeardownContext::enter(operator)
}

#[pyfunction]
fn exit(
    slf: &Bound<'_, PyAny>,
    exc_type: &Bound<'_, PyAny>,
    exc_val: &Bound<'_, PyAny>,
    exc_tb: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let _ = (exc_type, exc_val, exc_tb);
    SetupTeardownContext::exit(slf.py())
}

#[pyfunction]
fn operator_get<'py>(name: &str, slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    slf.getattr("operator")?.getattr(name)
}

#[pyfunction]
fn operator_set(name: &str, slf: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    slf.getattr("operator")?.setattr(name, value)
}

#[pyfunction]
fn as_setup<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    for reference in references(slf)? {
        reference?.get_item(0)?.setattr("is_setup", true)?;
    }
    Ok(slf.clone())
}

#[pyfunction(signature = (slf, *, setups=None, on_failure_fail_dagrun=None))]
fn as_teardown<'py>(
    slf: &Bound<'py, PyAny>,
    setups: Option<&Bound<'py, PyAny>>,
    on_failure_fail_dagrun: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let trigger = symbol(py, "airflow.sdk", "TriggerRule")?.getattr("ALL_DONE_SETUP_SUCCESS")?;
    let dependency = local(py, "DependencyMixin")?;
    let rshift = symbol(py, "operator", "rshift")?;
    for reference in references(slf)? {
        let operator = reference?.get_item(0)?;
        operator.setattr("is_teardown", true)?;
        operator.setattr("trigger_rule", &trigger)?;
        if let Some(value) = on_failure_fail_dagrun {
            operator.setattr("on_failure_fail_dagrun", value)?;
        }
        if let Some(setups) = setups {
            let singleton;
            let setups = if setups.is_instance(&dependency)?
                || setups.is_instance(&symbol(py, super::taskgroup::MODULE_PATH, "TaskGroup")?)?
            {
                singleton = PyTuple::new(py, [setups])?.into_any();
                &singleton
            } else {
                setups
            };
            for setup in setups.try_iter()? {
                let setup = setup?;
                setup.setattr("is_setup", true)?;
                rshift.call1((setup, &operator))?;
            }
        }
    }
    Ok(slf.clone())
}

fn lazy_sequence<'py>(
    slf: &Bound<'py, PyAny>,
    ti: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    local(slf.py(), "LazyXComSequence")?.call1((slf, ti, slf.py().None()))
}

#[pyfunction]
fn lazy_repr(slf: &Bound<'_, PyAny>) -> PyResult<String> {
    let length = slf.getattr("length")?.extract::<Option<usize>>()?;
    Ok(match length {
        None => "LazyXComSequence(<unevaluated length>)".into(),
        Some(n) => format!(
            "LazyXComSequence([{n} item{}])",
            if n == 1 { "" } else { "s" }
        ),
    })
}

#[pyfunction]
fn lazy_len<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let cached = slf.getattr("length")?;
    if !cached.is_none() {
        return Ok(cached);
    }
    let length = xcom::mapped_value(slf, None)?;
    slf.setattr("length", &length)?;
    Ok(length)
}

#[pyfunction]
fn lazy_item<'py>(slf: &Bound<'py, PyAny>, key: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    xcom::mapped_value(slf, Some(key))
}

#[pyfunction]
fn lazy_equal(slf: &Bound<'_, PyAny>, other: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = slf.py();
    if !other.is_instance(&sequence(py)?)? {
        return Ok(py.NotImplemented());
    }
    let mut right = other.try_iter()?;
    for left in slf.try_iter()? {
        let left = left?;
        if !matches!(right.next().transpose()?, Some(value) if left.eq(&value)?) {
            return Ok(false.into_pyobject(py)?.to_owned().into_any().unbind());
        }
    }
    Ok(right
        .next()
        .transpose()?
        .is_none()
        .into_pyobject(py)?
        .to_owned()
        .into_any()
        .unbind())
}

#[pyfunction]
fn lazy_hash(slf: &Bound<'_, PyAny>) -> PyResult<isize> {
    slf.py().get_type::<PyTuple>().call1((slf,))?.hash()
}

#[pyfunction]
fn plain_resolve<'py>(
    slf: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let ti = context.get_item("ti")?;
    let operator = slf.getattr("operator")?;
    let task_id = operator.getattr("task_id")?;
    let key = slf.getattr("key")?;
    if operator.getattr("is_mapped")?.is_truthy()?
        || super::taskgroup::outside_loop(&operator, &ti.getattr("task")?)?
    {
        return lazy_sequence(slf, &ti);
    }
    let group = operator.call_method0("get_closest_mapped_task_group")?;
    let map_indexes = if group.is_none() {
        py.None().into_bound(py)
    } else {
        let upstream_indexes = attr_or_none(&ti, "_upstream_map_indexes")?;
        if upstream_indexes.is_none() {
            let cached = attr_or_none(&ti, "_cached_template_context")?;
            let ti_count = if cached.is_truthy()? {
                cached.call_method1("get", ("expanded_ti_count",))?
            } else {
                py.None().into_bound(py)
            };
            let kwargs = PyDict::new(py);
            kwargs.set_item("upstream", &operator)?;
            kwargs.set_item("ti_count", ti_count)?;
            kwargs.set_item("session", py.None())?;
            let indexes = ti.call_method("get_relevant_upstream_map_indexes", (), Some(&kwargs))?;
            if indexes.is_none() {
                return lazy_sequence(slf, &ti);
            }
            indexes
        } else {
            upstream_indexes.call_method1("get", (&task_id, py.None()))?
        }
    };
    let kwargs = PyDict::new(py);
    kwargs.set_item("task_ids", &task_id)?;
    kwargs.set_item("key", &key)?;
    kwargs.set_item("default", notset(py)?)?;
    kwargs.set_item("map_indexes", map_indexes)?;
    let result = ti.call_method("xcom_pull", (), Some(&kwargs))?;
    if is_set(&result)? {
        return Ok(result);
    }
    if key.eq(RETURN_KEY)? || attr_or_none(&operator, "multiple_outputs")?.is_truthy()? {
        return Ok(py.None().into_bound(py));
    }
    Err(PyErr::from_value(
        symbol(py, "airflow.sdk.exceptions", "XComNotFound")?.call1((
            ti.getattr("dag_id")?,
            task_id,
            key,
        ))?,
    ))
}

fn sequence(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    symbol(py, "collections.abc", "Sequence")
}

fn check_container(value: &Bound<'_, PyAny>, operation: &str) -> PyResult<()> {
    if value.is_instance_of::<PyDict>() || value.is_instance(&sequence(value.py())?)? {
        return Ok(());
    }
    Err(PyValueError::new_err(format!(
        "XCom {operation} expects sequence or dict, not {}",
        value.get_type().name()?
    )))
}

#[pyfunction]
fn map_resolve<'py>(
    slf: &Bound<'py, PyAny>,
    context: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let value = slf.getattr("arg")?.call_method1("resolve", (context,))?;
    check_container(&value, "map")?;
    local(slf.py(), "_MapResult")?.call1((value, slf.getattr("callables")?))
}

#[pyfunction]
fn combined_resolve<'py>(
    slf: &Bound<'py, PyAny>,
    operation: &str,
    context: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let values = slf
        .getattr("args")?
        .try_iter()?
        .map(|arg| arg?.call_method1("resolve", (context,)))
        .collect::<PyResult<Vec<_>>>()?;
    for value in &values {
        check_container(value, operation)?;
    }
    let values = PyList::new(py, values)?;
    if operation == "zip" {
        let kwargs = PyDict::new(py);
        kwargs.set_item("fillvalue", slf.getattr("fillvalue")?)?;
        local(py, "_ZipResult")?.call((values,), Some(&kwargs))
    } else {
        local(py, "_ConcatResult")?.call1((values,))
    }
}

#[pyfunction]
fn map_item<'py>(
    slf: &Bound<'py, PyAny>,
    index: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let mut value = slf.getattr("value")?.get_item(index)?;
    for callable in slf.getattr("callables")?.try_iter()? {
        value = callable?.call1((value,))?;
    }
    Ok(value)
}

#[pyfunction]
fn map_len(slf: &Bound<'_, PyAny>) -> PyResult<usize> {
    slf.getattr("value")?.len()
}

fn lengths(values: &Bound<'_, PyAny>) -> PyResult<Vec<usize>> {
    values.try_iter()?.map(|value| value?.len()).collect()
}

#[pyfunction]
fn zip_len(slf: &Bound<'_, PyAny>) -> PyResult<usize> {
    let lengths = lengths(&slf.getattr("values")?)?;
    let length = if is_set(&slf.getattr("fillvalue")?)? {
        lengths.into_iter().max()
    } else {
        lengths.into_iter().min()
    };
    length.ok_or_else(|| PyValueError::new_err("zip() requires at least one value"))
}

#[pyfunction]
fn zip_item<'py>(
    slf: &Bound<'py, PyAny>,
    index: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyTuple>> {
    let py = slf.py();
    if index.ge(zip_len(slf)?)? {
        return Err(PyErr::from_value(
            py.get_type::<PyIndexError>().call1((index,))?,
        ));
    }
    let fill = slf.getattr("fillvalue")?;
    let row = slf
        .getattr("values")?
        .try_iter()?
        .map(|value| match value?.get_item(index) {
            Err(error)
                if error.is_instance_of::<PyIndexError>(py)
                    || error.is_instance_of::<PyKeyError>(py) =>
            {
                Ok(fill.clone())
            }
            result => result,
        })
        .collect::<PyResult<Vec<_>>>()?;
    PyTuple::new(py, row)
}

#[pyfunction]
fn concat_len(slf: &Bound<'_, PyAny>) -> PyResult<usize> {
    let values = slf.getattr("values")?;
    values.try_iter()?.try_fold(0usize, |total, value| {
        total
            .checked_add(value?.len()?)
            .ok_or_else(|| PyOverflowError::new_err("XCom sequence length exceeds platform limits"))
    })
}

#[pyfunction]
fn concat_item<'py>(
    slf: &Bound<'py, PyAny>,
    index: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = slf.py();
    let index = symbol(py, "operator", "index")?.call1((index,))?;
    let index = if index.lt(0)? {
        index.call_method1("__add__", (concat_len(slf)?,))?
    } else {
        index
    };
    let error = || PyIndexError::new_err("list index out of range");
    let mut index = index.extract::<usize>().map_err(|_| error())?;
    for value in slf.getattr("values")?.try_iter()? {
        let value = value?;
        let len = value.len()?;
        if index >= len {
            index -= len;
        } else if value.is_instance(&sequence(py)?)? {
            return value.get_item(index);
        } else {
            return value.try_iter()?.nth(index).ok_or_else(error)?;
        }
    }
    Err(error())
}

#[pyfunction]
fn map_repr(slf: &Bound<'_, PyAny>) -> PyResult<String> {
    let mut repr = slf.getattr("arg")?.repr()?.to_str()?.to_owned();
    for callable in slf.getattr("callables")?.try_iter()? {
        let callable = callable?;
        let name = if callable.is_callable() {
            callable.getattr("__name__")?.str()?.to_str()?.to_owned()
        } else {
            let text = callable.extract::<String>().unwrap_or_default();
            let mut words = text.split_whitespace();
            match (words.next(), words.next(), words.next()) {
                (Some("def"), Some(name), Some(_)) => name.to_owned(),
                _ => "<function>".to_owned(),
            }
        };
        repr.push_str(&format!(".map({name})"));
    }
    Ok(repr)
}

#[pyfunction]
fn combined_repr(slf: &Bound<'_, PyAny>, operation: &str) -> PyResult<String> {
    let mut args = slf.getattr("args")?.try_iter()?;
    let first = args
        .next()
        .transpose()?
        .ok_or_else(|| pyo3::exceptions::PyStopIteration::new_err(()))?
        .repr()?;
    let mut rest = args
        .map(|arg| Ok(arg?.repr()?.to_str()?.to_owned()))
        .collect::<PyResult<Vec<_>>>()?
        .join(", ");
    if operation == "zip" {
        let fill = slf.getattr("fillvalue")?;
        if is_set(&fill)? {
            rest.push_str(&format!(", fillvalue={}", fill.repr()?));
        }
    }
    Ok(format!("{first}.{operation}({rest})"))
}

#[pyfunction]
fn plain_serialize<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let data = PyDict::new(slf.py());
    data.set_item("task_id", slf.getattr("operator")?.getattr("task_id")?)?;
    data.set_item("key", slf.getattr("key")?)?;
    Ok(data)
}

#[pyfunction]
fn map_serialize<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let py = slf.py();
    let data = PyDict::new(py);
    let getsource = symbol(py, "inspect", "getsource")?;
    let callables = PyList::empty(py);
    for callable in slf.getattr("callables")?.try_iter()? {
        let callable = callable?;
        if callable.is_callable() {
            callables.append(getsource.call1((callable,))?)?;
        } else {
            callables.append(callable)?;
        }
    }
    data.set_item("arg", serialize_xcom_arg(&slf.getattr("arg")?)?)?;
    data.set_item("callables", callables)?;
    Ok(data)
}

#[pyfunction]
fn combined_serialize<'py>(
    slf: &Bound<'py, PyAny>,
    operation: &str,
) -> PyResult<Bound<'py, PyDict>> {
    let py = slf.py();
    let data = PyDict::new(py);
    let args = slf
        .getattr("args")?
        .try_iter()?
        .map(|arg| serialize_xcom_arg(&arg?))
        .collect::<PyResult<Vec<_>>>()?;
    data.set_item("args", PyList::new(py, args)?)?;
    if operation == "zip" {
        let fill = slf.getattr("fillvalue")?;
        if is_set(&fill)? {
            data.set_item("fillvalue", fill)?;
        }
    }
    Ok(data)
}

#[pyfunction]
fn serialize_xcom_arg<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = value.py();
    for (name, tag) in [
        ("PlainXComArg", ""),
        ("ConcatXComArg", "concat"),
        ("MapXComArg", "map"),
        ("ZipXComArg", "zip"),
    ] {
        if value.is_instance(&local(py, name)?)? {
            let serialized = value.call_method0("_serialize")?;
            if tag.is_empty() {
                return Ok(serialized);
            }
            let data = PyDict::new(py);
            data.set_item("type", tag)?;
            data.update(serialized.cast::<PyMapping>()?)?;
            return Ok(data.into_any());
        }
    }
    Err(pyo3::exceptions::PyStopIteration::new_err(()))
}

#[pyfunction(name = "get_task_map_length")]
fn task_map_length(
    xcom_arg: &Bound<'_, PyAny>,
    resolved_val: &Bound<'_, PyAny>,
    upstream_map_indexes: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let _ = (xcom_arg, resolved_val, upstream_map_indexes);
    Err(PyNotImplementedError::new_err(()))
}

#[pyfunction]
fn plain_length<'py>(
    xcom_arg: &Bound<'py, PyAny>,
    resolved_val: &Bound<'py, PyAny>,
    upstream_map_indexes: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = xcom_arg.py();
    let task_id = xcom_arg.getattr("operator")?.getattr("task_id")?;
    let count = upstream_map_indexes.call_method1("get", (task_id,))?;
    let mult = symbol(py, "operator", "mul")?;
    if count.is_truthy()? {
        mult.call1((count, resolved_val.len()?))
    } else {
        Ok(resolved_val.len()?.into_pyobject(py)?.into_any())
    }
}

#[pyfunction]
fn map_length<'py>(
    xcom_arg: &Bound<'py, PyAny>,
    resolved_val: &Bound<'py, PyAny>,
    upstream_map_indexes: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = xcom_arg.py();
    let value = if resolved_val.is_instance(&local(py, "_MapResult")?)? {
        resolved_val.getattr("value")?
    } else {
        resolved_val.clone()
    };
    local(py, "get_task_map_length")?.call1((xcom_arg.getattr("arg")?, value, upstream_map_indexes))
}

#[pyfunction]
fn combined_length<'py>(
    operation: &str,
    xcom_arg: &Bound<'py, PyAny>,
    resolved_val: &Bound<'py, PyAny>,
    upstream_map_indexes: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = xcom_arg.py();
    let length = local(py, "get_task_map_length")?;
    let result_type = if operation == "concat" {
        "_ConcatResult"
    } else {
        "_ZipResult"
    };
    let components = if resolved_val.is_instance(&local(py, result_type)?)? {
        Some(resolved_val.getattr("values")?)
    } else {
        None
    };
    // The runner supplies a composite result. Pair each reference with its
    // resolved input so nested expressions can compute their own lengths.
    let values = xcom_arg
        .getattr("args")?
        .try_iter()?
        .enumerate()
        .map(|(index, arg)| {
            let value = match &components {
                Some(components) => components.get_item(index)?,
                None => resolved_val.clone(),
            };
            length.call1((arg?, value, upstream_map_indexes))
        })
        .collect::<PyResult<Vec<_>>>()?;
    if values.iter().any(Bound::is_none) {
        return Ok(py.None().into_bound(py));
    }
    let aggregate = if operation == "concat" {
        "sum"
    } else if is_set(&xcom_arg.getattr("fillvalue")?)? {
        "max"
    } else {
        "min"
    };
    symbol(py, "builtins", aggregate)?.call1((PyList::new(py, values)?,))
}

fn namespace(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    let ns = PyDict::new(py);
    ns.set_item("__module__", MODULE_PATH)?;
    Ok(ns)
}

fn data_class<'py>(
    module: &Bound<'py, PyModule>,
    name: &str,
    base: &Bound<'py, PyAny>,
    ns: &Bound<'py, PyDict>,
    fields: &[(&str, Bound<'py, PyAny>)],
) -> PyResult<Bound<'py, PyAny>> {
    let py = module.py();
    let attrs = py.import("attrs")?;
    for (key, field) in fields {
        ns.set_item(key, field)?;
    }
    // type() honors Sequence's ABC metaclass and keeps the canonical module name.
    let cls = py
        .get_type::<pyo3::types::PyType>()
        .call1((name, (base,), ns))?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("auto_attribs", false)?;
    let cls = attrs.call_method("define", (cls,), Some(&kwargs))?;
    module.add(name, &cls)?;
    Ok(cls)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let builtins = py.import("builtins")?;
    let functools = py.import("functools")?;
    let attrs = py.import("attrs")?;
    let partial = functools.getattr("partial")?;
    let method = functools.getattr("partialmethod")?;
    let staticmethod = builtins.getattr("staticmethod")?;
    let property = builtins.getattr("property")?;
    let mixins = py.import(super::param::MODULE_PATH)?;
    for name in ["DependencyMixin", "ResolveMixin", "NOTSET"] {
        module.add(name, mixins.getattr(name)?)?;
    }

    // Keep Airflow's mixin identities for templating and dependency operations.
    // Delay imports of operators and decorators until methods need them.
    macro_rules! methods {
        ($ns:expr, $($name:literal => $func:ident),* $(,)?) => {
            $($ns.set_item($name, method.call1((wrap_pyfunction!($func, module)?,))?)?;)*
        };
    }
    let base = namespace(py)?;
    base.set_item(
        "__doc__",
        "Reference to an XCom value pushed from another operator.",
    )?;
    base.set_item(
        "__new__",
        staticmethod.call1((wrap_pyfunction!(new_arg, module)?,))?,
    )?;
    for (name, f) in [
        (
            "iter_xcom_references",
            wrap_pyfunction!(iter_xcom_references, module)?,
        ),
        (
            "apply_upstream_relationship",
            wrap_pyfunction!(apply_upstream_relationship, module)?,
        ),
    ] {
        base.set_item(name, staticmethod.call1((f,))?)?;
    }
    for name in ["roots", "leaves"] {
        base.set_item(
            name,
            property.call1((wrap_pyfunction!(endpoints, module)?,))?,
        )?;
    }
    methods!(
        base,
        "iter_references" => unsupported,
        "resolve" => unsupported_resolve,
        "_serialize" => unsupported,
        "set_upstream" => set_upstream,
        "set_downstream" => set_downstream,
        "map" => map,
        "zip" => zip,
        "concat" => concat,
        "__enter__" => enter,
        "__exit__" => exit,
    );
    let base = builtins.getattr("type")?.call1((
        "XComArg",
        (
            mixins.getattr("ResolveMixin")?,
            mixins.getattr("DependencyMixin")?,
        ),
        base,
    ))?;
    module.add("XComArg", &base)?;

    let plain = namespace(py)?;
    methods!(
        plain,
        "__getitem__" => plain_getitem,
        "__iter__" => plain_iter,
        "__repr__" => plain_repr,
        "__str__" => plain_str,
        "_serialize" => plain_serialize,
        "iter_references" => plain_references,
        "resolve" => plain_resolve,
        "as_setup" => as_setup,
        "as_teardown" => as_teardown,
    );
    for name in ["is_setup", "is_teardown", "on_failure_fail_dagrun"] {
        let getter = partial.call1((wrap_pyfunction!(operator_get, module)?, name))?;
        let setter = partial.call1((wrap_pyfunction!(operator_set, module)?, name))?;
        plain.set_item(name, property.call1((getter, setter))?)?;
    }

    let field = || attrs.call_method0("field");
    let operator_field = field()?;
    let key_options = PyDict::new(py);
    key_options.set_item("default", RETURN_KEY)?;
    let key_field = attrs.call_method("field", (), Some(&key_options))?;
    let plain_cls = data_class(
        module,
        "PlainXComArg",
        &base,
        &plain,
        &[("operator", operator_field), ("key", key_field)],
    )?;

    let map_ns = namespace(py)?;
    methods!(
        map_ns,
        "__attrs_post_init__" => validate_map,
        "__repr__" => map_repr,
        "_serialize" => map_serialize,
        "iter_references" => map_references,
        "resolve" => map_resolve,
    );
    let map_cls = data_class(
        module,
        "MapXComArg",
        &base,
        &map_ns,
        &[("arg", field()?), ("callables", field()?)],
    )?;

    let fill_options = PyDict::new(py);
    fill_options.set_item("default", notset(py)?)?;
    fill_options.set_item("kw_only", true)?;
    let fill_field = || attrs.call_method("field", (), Some(&fill_options));
    let args_options = PyDict::new(py);
    args_options.set_item(
        "validator",
        attrs.getattr("validators")?.call_method1("min_len", (1,))?,
    )?;

    let dispatch = functools.call_method1(
        "singledispatch",
        (wrap_pyfunction!(task_map_length, module)?,),
    )?;
    dispatch.call_method1(
        "register",
        (plain_cls, wrap_pyfunction!(plain_length, module)?),
    )?;
    dispatch.call_method1("register", (map_cls, wrap_pyfunction!(map_length, module)?))?;
    for (operation, name) in [("zip", "ZipXComArg"), ("concat", "ConcatXComArg")] {
        let ns = namespace(py)?;
        methods!(ns, "iter_references" => combined_references);
        for (name, f) in [
            ("__repr__", wrap_pyfunction!(combined_repr, module)?),
            ("_serialize", wrap_pyfunction!(combined_serialize, module)?),
            ("resolve", wrap_pyfunction!(combined_resolve, module)?),
        ] {
            ns.set_item(name, method.call1((f, operation))?)?;
        }
        let mut fields = vec![("args", attrs.call_method("field", (), Some(&args_options))?)];
        if operation == "zip" {
            fields.push(("fillvalue", fill_field()?));
        }
        let cls = data_class(module, name, &base, &ns, &fields)?;
        let length = partial.call1((wrap_pyfunction!(combined_length, module)?, operation))?;
        dispatch.call_method1("register", (cls, length))?;
    }
    module.add("get_task_map_length", dispatch)?;
    module.add_function(wrap_pyfunction!(serialize_xcom_arg, module)?)?;

    let sequence = sequence(py)?;
    let lazy = namespace(py)?;
    methods!(lazy, "__getitem__" => lazy_item, "__len__" => lazy_len, "__repr__" => lazy_repr, "__eq__" => lazy_equal, "__hash__" => lazy_hash);
    data_class(
        module,
        "LazyXComSequence",
        &sequence,
        &lazy,
        &[("arg", field()?), ("ti", field()?), ("length", field()?)],
    )?;
    let map_result = namespace(py)?;
    methods!(map_result, "__getitem__" => map_item, "__len__" => map_len);
    data_class(
        module,
        "_MapResult",
        &sequence,
        &map_result,
        &[("value", field()?), ("callables", field()?)],
    )?;
    let zip_result = namespace(py)?;
    methods!(zip_result, "__getitem__" => zip_item, "__len__" => zip_len);
    data_class(
        module,
        "_ZipResult",
        &sequence,
        &zip_result,
        &[("values", field()?), ("fillvalue", fill_field()?)],
    )?;
    let concat_result = namespace(py)?;
    methods!(concat_result, "__getitem__" => concat_item, "__len__" => concat_len);
    data_class(
        module,
        "_ConcatResult",
        &sequence,
        &concat_result,
        &[("values", field()?)],
    )?;

    // The SDK publishes this alias from the defining module as well.
    let callable = symbol(py, "collections.abc", "Callable")?;
    let any = symbol(py, "typing", "Any")?;
    module.add(
        "MapCallables",
        sequence.get_item(callable.get_item((PyList::new(py, [&any])?, &any))?)?,
    )?;
    Ok(())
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
