use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyFrozenSet, PyList, PyString, PyTuple, PyType};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.partition_mappers.window";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction(signature = (instance, *, direction))]
fn init_direction(instance: &Bound<'_, PyAny>, direction: &Bound<'_, PyAny>) -> PyResult<()> {
    let direction = instance.getattr("Direction")?.call1((direction,))?;
    instance.setattr("direction", direction)
}

#[pyfunction]
fn serialize<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let data = PyDict::new(instance.py());
    data.set_item(
        "direction",
        instance.getattr("direction")?.getattr("value")?,
    )?;
    Ok(data)
}

#[pyfunction]
fn deserialize<'py>(
    cls: &Bound<'py, PyAny>,
    data: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let direction = cls
        .getattr("Direction")?
        .call1((data.get_item("direction")?,))?;
    let kwargs = PyDict::new(cls.py());
    kwargs.set_item("direction", direction)?;
    cls.call((), Some(&kwargs))
}

#[pyfunction]
fn convert_segments<'py>(segments: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyFrozenSet>> {
    let py = segments.py();
    let string_type = py.get_type::<PyString>();
    // Validate every key before hashing or removing duplicates.
    let validated = PyList::empty(py);
    for (index, item) in segments.try_iter()?.enumerate() {
        let item = item?;
        if !item.is_instance(string_type.as_any())? {
            let message = PyString::new(
                py,
                "SegmentWindow segment keys must be str; got {!r} at index {}: {!r}",
            )
            .call_method1(
                "format",
                (item.get_type().getattr("__name__")?, index, item),
            )?;
            return Err(PyValueError::new_err(message.unbind()));
        }
        if !item.is_truthy()? {
            return Err(PyValueError::new_err(format!(
                "SegmentWindow segment keys must be non-empty; got an empty string at index {index}."
            )));
        }
        validated.append(item)?;
    }
    let result = py
        .get_type::<PyFrozenSet>()
        .call1((validated,))?
        .cast_into::<PyFrozenSet>()?;
    if result.is_empty() {
        return Err(PyValueError::new_err(
            "SegmentWindow requires at least one segment key; got an empty iterable.",
        ));
    }
    Ok(result)
}

// PyO3 functions need a descriptor to bind the receiver and expose annotations.
#[pyclass(dict, module = "airflow.sdk.definitions.partition_mappers.window")]
struct WindowMethod {
    function: Py<PyAny>,
}

#[pymethods]
impl WindowMethod {
    fn __get__<'py>(
        slf: &Bound<'py, Self>,
        instance: Option<&Bound<'py, PyAny>>,
        _owner: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        match instance {
            Some(instance) => slf
                .py()
                .import("types")?
                .getattr("MethodType")?
                .call1((slf, instance)),
            None => Ok(slf.as_any().clone()),
        }
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn __call__<'py>(
        &self,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.function.bind(args.py()).call(args, kwargs)
    }
}

fn annotated_method<'py>(
    module: &Bound<'py, PyModule>,
    function: Bound<'py, PyAny>,
    qualname: &str,
    parameter: Option<(&str, Bound<'py, PyAny>)>,
    returns: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, WindowMethod>> {
    let py = function.py();
    let signature = py
        .import("inspect")?
        .call_method1("signature", (&function,))?;
    let annotations = PyDict::new(py);
    let parameters = PyList::empty(py);
    for param in signature
        .getattr("parameters")?
        .call_method0("values")?
        .try_iter()?
    {
        let mut param = param?;
        if let Some((name, annotation)) = &parameter
            && param.getattr("name")?.eq(*name)?
        {
            annotations.set_item(name, annotation)?;
            let options = PyDict::new(py);
            options.set_item("annotation", annotation)?;
            param = param.call_method("replace", (), Some(&options))?;
        }
        parameters.append(param)?;
    }
    annotations.set_item("return", &returns)?;
    let options = PyDict::new(py);
    options.set_item("parameters", parameters)?;
    options.set_item("return_annotation", returns)?;
    let method = Bound::new(
        py,
        WindowMethod {
            function: function.unbind(),
        },
    )?;
    method.setattr("__name__", qualname.rsplit('.').next().unwrap_or(qualname))?;
    method.setattr("__qualname__", qualname)?;
    method.setattr("__annotations__", annotations)?;
    method.setattr("__globals__", module.dict())?;
    method.setattr(
        "__signature__",
        signature.call_method("replace", (), Some(&options))?,
    )?;
    Ok(method)
}

fn window_namespace<'py>(
    decoded_type: &Bound<'py, PyAny>,
    doc: &str,
) -> PyResult<(Bound<'py, PyDict>, Bound<'py, PyDict>)> {
    let py = decoded_type.py();
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__doc__", doc)?;
    namespace.set_item("expected_decoded_type", decoded_type)?;
    let annotations = PyDict::new(py);
    annotations.set_item("expected_decoded_type", "ClassVar[type]")?;
    namespace.set_item("__annotations__", &annotations)?;
    Ok((namespace, annotations))
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let builtins = py.import("builtins")?;
    let typing = py.import("typing")?;
    module.add("ClassVar", typing.getattr("ClassVar")?)?;
    let class = py.get_type::<PyType>();
    let string = py.get_type::<PyString>();
    let datetime = py.import("datetime")?.getattr("datetime")?;

    let enum_options = PyDict::new(py);
    enum_options.set_item("type", &string)?;
    enum_options.set_item("module", MODULE_PATH)?;
    enum_options.set_item("qualname", "Window.Direction")?;
    let direction = py.import("enum")?.getattr("Enum")?.call(
        (
            "Direction",
            vec![("BACKWARD", "backward"), ("FORWARD", "forward")],
        ),
        Some(&enum_options),
    )?;
    direction.setattr(
        "__doc__",
        "Direction of fan-out relative to the upstream key.",
    )?;

    let (namespace, _) = window_namespace(
        string.as_any(),
        "Describes which upstream keys roll up into one downstream partition.\n\n\
         A RollupMapper pairs this declaration with an upstream mapper that\n\
         normalizes the keys. The scheduler expands the window using the\n\
         corresponding Airflow core type.\n\
         FORWARD is the default and starts at the upstream key. BACKWARD\n\
         ends at that key. A sliding window also requires the paired mapper\n\
         to return every downstream partition that uses each upstream key.",
    )?;
    namespace.set_item("Direction", &direction)?;
    let defaults = PyDict::new(py);
    defaults.set_item("direction", direction.getattr("FORWARD")?)?;
    let init = py.import("functools")?.getattr("partial")?.call(
        (wrap_pyfunction!(init_direction, module)?,),
        Some(&defaults),
    )?;
    namespace.set_item(
        "__init__",
        annotated_method(
            module,
            init,
            "Window.__init__",
            Some(("direction", direction)),
            py.None().into_bound(py),
        )?,
    )?;
    let serialized_type = py
        .get_type::<PyDict>()
        .get_item((&string, typing.getattr("Any")?))?;
    namespace.set_item(
        "serialize",
        annotated_method(
            module,
            wrap_pyfunction!(serialize, module)?.into_any(),
            "Window.serialize",
            None,
            serialized_type.clone(),
        )?,
    )?;
    let deserialize = annotated_method(
        module,
        wrap_pyfunction!(deserialize, module)?.into_any(),
        "Window.deserialize",
        Some(("data", serialized_type)),
        PyString::new(py, "Window").into_any(),
    )?;
    namespace.set_item(
        "deserialize",
        builtins.getattr("classmethod")?.call1((deserialize,))?,
    )?;
    let window = class.call1(("Window", PyTuple::empty(py), namespace))?;
    module.add("Window", &window)?;

    let bases = PyTuple::new(py, [&window])?;
    for (name, doc) in [
        (
            "HourWindow",
            "Sixty consecutive minute keys making up one hour.",
        ),
        (
            "DayWindow",
            "Twenty-four consecutive hourly keys making up one day.",
        ),
        (
            "WeekWindow",
            "Seven consecutive daily keys making up one week.",
        ),
        (
            "MonthWindow",
            "All daily keys making up one calendar month.",
        ),
        (
            "QuarterWindow",
            "Three consecutive monthly keys making up one calendar quarter.",
        ),
        (
            "YearWindow",
            "Twelve consecutive monthly keys making up one calendar year.",
        ),
    ] {
        let (namespace, _) = window_namespace(&datetime, doc)?;
        module.add(name, class.call1((name, &bases, namespace))?)?;
    }

    let attrs = py.import("attrs")?;
    let (namespace, annotations) = window_namespace(
        string.as_any(),
        "A fixed set of string keys for a categorical rollup.\n\n\
         Accepts any iterable of non-empty strings, removes duplicate keys,\n\
         and raises ValueError if the iterable is empty or contains an invalid key.",
    )?;
    annotations.set_item("_segments", "frozenset[str]")?;
    let options = PyDict::new(py);
    options.set_item(
        "converter",
        annotated_method(
            module,
            wrap_pyfunction!(convert_segments, module)?.into_any(),
            "_convert_segments",
            Some(("segments", PyString::new(py, "Iterable[str]").into_any())),
            PyString::new(py, "frozenset[str]").into_any(),
        )?,
    )?;
    namespace.set_item(
        "_segments",
        attrs.getattr("field")?.call((), Some(&options))?,
    )?;
    let segment = class.call1(("SegmentWindow", bases, namespace))?;
    module.add("SegmentWindow", attrs.call_method1("define", (segment,))?)?;
    Ok(())
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    Ok(MODULE
        .get_or_try_init(py, || create_module(py).map(Bound::unbind))?
        .bind(py)
        .clone())
}
