use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyTuple};

// Pluggy 1.7 discovers staticmethod descriptors and reads positional names
// from the unwrapped callable's code metadata, ignoring __signature__.
// Derive both views from one declaration without generating Python bytecode.
pub(super) fn callable<'py>(
    py: Python<'py>,
    module: &str,
    name: &str,
    args: &[(&str, &str)],
    result: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let inspect = py.import("inspect")?;
    let parameter = inspect.getattr("Parameter")?;
    let kind = parameter.getattr("POSITIONAL_OR_KEYWORD")?;
    let parameters = PyList::empty(py);
    let annotations = PyDict::new(py);
    for &(arg, annotation) in args {
        let options = PyDict::new(py);
        if !annotation.is_empty() {
            options.set_item("annotation", annotation)?;
            annotations.set_item(arg, annotation)?;
        }
        parameters.append(parameter.call((arg, &kind), Some(&options))?)?;
    }
    annotations.set_item("return", result)?;
    let options = PyDict::new(py);
    options.set_item("return_annotation", result)?;
    let signature = inspect
        .getattr("Signature")?
        .call((parameters,), Some(&options))?;
    let spec = py
        .import("functools")?
        .getattr("partial")?
        .call1((wrap_pyfunction!(bind_spec, py)?, &signature))?;
    let code = py.import("types")?.getattr("SimpleNamespace")?.call0()?;
    code.setattr("co_argcount", args.len())?;
    code.setattr(
        "co_varnames",
        PyTuple::new(py, args.iter().map(|arg| arg.0))?,
    )?;
    spec.setattr("__code__", code)?;
    spec.setattr("__defaults__", py.None())?;
    spec.setattr("__signature__", signature)?;
    spec.setattr("__annotations__", annotations)?;
    spec.setattr("__name__", name)?;
    spec.setattr("__qualname__", name)?;
    spec.setattr("__module__", module)?;
    Ok(spec)
}

#[pyfunction(signature = (signature, /, *args, **kwargs))]
fn bind_spec(
    signature: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    signature.call_method("bind", args, kwargs)?;
    Ok(())
}
