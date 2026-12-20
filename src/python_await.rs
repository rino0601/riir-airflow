use std::sync::Mutex;

use pyo3::exceptions::{PyRuntimeError, PyStopIteration};
use pyo3::prelude::*;
use pyo3::pyclass::{PyTraverseError, PyVisit};
use pyo3::types::{PyCFunction, PyDict, PyTuple, PyType};

// The Python coroutine awaits each step in the caller's task. Rust selects
// the operation and its continuation, while asyncio handles cancellation and context.
pub(crate) type AsyncStep<'py> = (Bound<'py, PyAny>, Option<Bound<'py, PyCFunction>>);

pub(crate) fn continue_with<'py>(
    pending: Bound<'py, PyAny>,
    resume: impl for<'a> Fn(&Bound<'a, PyTuple>) -> PyResult<AsyncStep<'a>> + Send + Sync + 'static,
) -> PyResult<AsyncStep<'py>> {
    continue_with_result(pending, move |value, _| resume(value?))
}

pub(crate) fn continue_with_result<'py>(
    pending: Bound<'py, PyAny>,
    resume: impl for<'a> Fn(PyResult<&Bound<'a, PyTuple>>, Python<'a>) -> PyResult<AsyncStep<'a>>
    + Send
    + Sync
    + 'static,
) -> PyResult<AsyncStep<'py>> {
    let continuation = PyCFunction::new_closure(pending.py(), None, None, move |args, _| {
        let outcome = if args.len() == 2 {
            Err(PyErr::from_value(args.get_item(1)?))
        } else {
            Ok(args)
        };
        let (value, next) = resume(outcome, args.py())?;
        PyResult::Ok((value.unbind(), next.map(Bound::unbind)))
    })?;
    Ok((pending, Some(continuation)))
}
// Use a stateless async context decorator to produce a Python coroutine that
// awaits in the calling task. Rust drives the sequence of operations.
fn async_decorator(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let contextlib = py.import("contextlib")?;
    let bases = (
        contextlib.getattr("AsyncContextDecorator")?,
        contextlib.getattr("nullcontext")?,
    );
    py.get_type::<PyType>()
        .call1(("_NativeAsyncContext", bases, PyDict::new(py)))?
        .call0()
}

#[pyclass(module = "riir_airflow._lowlevel")]
struct AwaitSteps {
    await_value: Py<PyAny>,
    result: Option<Py<PyAny>>,
    pending: Option<(Py<PyAny>, Py<PyAny>)>,
}

#[pymethods]
impl AwaitSteps {
    fn __await__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    fn __iter__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    fn __next__(&mut self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        self.send(py.None().bind(py))
    }

    fn send(&mut self, value: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let args = PyTuple::new(value.py(), [value])?;
        self.advance("send", &args)
    }

    #[pyo3(signature = (*args))]
    fn throw(&mut self, args: &Bound<'_, PyTuple>) -> PyResult<Py<PyAny>> {
        self.advance("throw", args)
    }

    fn close(&mut self, py: Python<'_>) -> PyResult<()> {
        self.result = None;
        if let Some((pending, _)) = self.pending.take() {
            pending.bind(py).call_method0("close")?;
        }
        Ok(())
    }

    fn __traverse__(&self, visit: PyVisit<'_>) -> Result<(), PyTraverseError> {
        visit.call(&self.await_value)?;
        visit.call(&self.result)?;
        if let Some((pending, resume)) = &self.pending {
            visit.call(pending)?;
            visit.call(resume)?;
        }
        Ok(())
    }

    fn __clear__(&mut self) {
        self.result = None;
        self.pending = None;
    }
}

pub(crate) fn await_step<'py>(step: AsyncStep<'py>) -> PyResult<Bound<'py, PyAny>> {
    let py = step.0.py();
    let mut steps = AwaitSteps {
        await_value: await_value(&async_decorator(py)?)?.unbind(),
        result: None,
        pending: None,
    };
    steps.accept_step(step.into_pyobject(py)?.into_any())?;
    Ok(Bound::new(py, steps)?.into_any())
}

impl AwaitSteps {
    fn accept_step(&mut self, result: Bound<'_, PyAny>) -> PyResult<()> {
        let py = result.py();
        let (value, resume): (Py<PyAny>, Option<Py<PyAny>>) = result.extract()?;
        if let Some(resume) = resume {
            // Python performs the await, including generator-based coroutines
            // and forwarding exceptions into the underlying await iterator.
            let pending = self.await_value.bind(py).call1(((value,),))?;
            self.pending = Some((pending.unbind(), resume));
        } else {
            self.result = Some(value);
        }
        Ok(())
    }

    fn advance(&mut self, mut method: &str, args: &Bound<'_, PyTuple>) -> PyResult<Py<PyAny>> {
        let py = args.py();
        let mut args = args.clone();
        while let Some((pending, resume)) = self.pending.take() {
            match pending.bind(py).call_method1(method, &args) {
                Ok(yielded) => {
                    self.pending = Some((pending, resume));
                    return Ok(yielded.unbind());
                }
                Err(error) => {
                    let step = if error.is_instance_of::<PyStopIteration>(py) {
                        resume.bind(py).call1((error.value(py).getattr("value")?,))
                    } else {
                        resume.bind(py).call1((py.None(), error.value(py)))
                    }
                    .map_err(|error| {
                        if error.is_instance_of::<PyStopIteration>(py) {
                            // An exception from a continuation is not an await result.
                            let runtime_error =
                                PyRuntimeError::new_err("coroutine raised StopIteration");
                            runtime_error.set_cause(py, Some(error));
                            runtime_error
                        } else {
                            error
                        }
                    })?;
                    self.accept_step(step)?;
                    method = "send";
                    args = PyTuple::new(py, [py.None()])?;
                }
            }
        }
        Err(PyStopIteration::new_err((self
            .result
            .take()
            .unwrap_or_else(|| py.None()),)))
    }
}

fn await_value<'py>(decorate: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let first_item = decorate
        .py()
        .import("operator")?
        .getattr("itemgetter")?
        .call1((0,))?;
    decorate.call1((first_item,))
}

pub(crate) struct AsyncMethods<'py> {
    decorate: Bound<'py, PyAny>,
    await_value: Bound<'py, PyAny>,
    module: &'static str,
    class: &'static str,
}

impl<'py> AsyncMethods<'py> {
    pub(crate) fn new(
        py: Python<'py>,
        module: &'static str,
        class: &'static str,
    ) -> PyResult<Self> {
        let decorate = async_decorator(py)?;
        let await_value = await_value(&decorate)?;
        Ok(Self {
            decorate,
            await_value,
            module,
            class,
        })
    }

    pub(crate) fn wrap(&self, start: Bound<'py, PyCFunction>) -> PyResult<Bound<'py, PyAny>> {
        let py = start.py();
        let start_step = start.clone().unbind();
        let await_value = self.await_value.clone().unbind();
        let call = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let mut pending = AwaitSteps {
                await_value: await_value.clone_ref(args.py()),
                result: None,
                pending: None,
            };
            pending.accept_step(start_step.bind(args.py()).call(args, kwargs)?)?;
            Bound::new(args.py(), pending).map(Bound::unbind)
        })?;
        let method = self.decorate.call1((call,))?;
        let name: String = start.getattr("__name__")?.extract()?;
        method.setattr("__name__", &name)?;
        let qualname = if self.class.is_empty() {
            name.clone()
        } else {
            format!("{}.{name}", self.class)
        };
        method.setattr("__qualname__", qualname)?;
        method.setattr("__module__", self.module)?;
        method.setattr("__doc__", start.getattr("__doc__")?)?;
        method.setattr("__wrapped__", start)?;
        Ok(method)
    }
}

// A sync operation and its async counterpart share the same continuation.
// Async calls await SDK I/O in the current Python task.
pub(crate) trait OperationCall: Send + 'static {
    fn invoke(&self, py: Python<'_>, asynchronous: bool) -> PyResult<Py<PyAny>>;
}

type Resume<C> = Box<dyn FnOnce(Python<'_>, PyResult<Py<PyAny>>) -> PyResult<Operation<C>> + Send>;

pub(crate) enum Operation<C> {
    Done(Py<PyAny>),
    Call(C, Resume<C>),
}

pub(crate) fn run_sync<C: OperationCall>(
    py: Python<'_>,
    mut step: Operation<C>,
) -> PyResult<Py<PyAny>> {
    loop {
        match step {
            Operation::Done(value) => return Ok(value),
            Operation::Call(call, resume) => step = resume(py, call.invoke(py, false))?,
        }
    }
}

pub(crate) fn run_async<C: OperationCall>(
    py: Python<'_>,
    mut step: Operation<C>,
) -> PyResult<AsyncStep<'_>> {
    loop {
        match step {
            Operation::Done(value) => return Ok((value.into_bound(py), None)),
            Operation::Call(call, resume) => match call.invoke(py, true) {
                Ok(awaitable) => {
                    let resume = Mutex::new(Some(resume));
                    return continue_with_result(awaitable.into_bound(py), move |result, py| {
                        let resume = resume
                            .lock()
                            .expect("continuation mutex poisoned")
                            .take()
                            .ok_or_else(|| PyRuntimeError::new_err("Operation already resumed"))?;
                        let result = result.and_then(|args| args.get_item(0).map(Bound::unbind));
                        run_async(py, resume(py, result)?)
                    });
                }
                Err(error) => step = resume(py, Err(error))?,
            },
        }
    }
}

pub(crate) fn later<C: OperationCall>(
    call: C,
    resume: impl FnOnce(Python<'_>, PyResult<Py<PyAny>>) -> PyResult<Operation<C>> + Send + 'static,
) -> Operation<C> {
    Operation::Call(call, Box::new(resume))
}
