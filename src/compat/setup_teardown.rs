use super::python::sdk::definitions::decorators::setup_teardown::error;
use pyo3::{prelude::*, types::PyList};
type Obj<'py> = Bound<'py, PyAny>;
#[pyclass]
pub(crate) struct SetupTeardownContext;

fn stack(py: Python<'_>) -> PyResult<Obj<'_>> {
    py.get_type::<SetupTeardownContext>().getattr("_scope")
}

fn current(py: Python<'_>) -> PyResult<Obj<'_>> {
    stack(py)?.call_method1("get", (py.None(),))
}

// Immutable snapshots keep copied Python contexts independent. Each scope
// owns its work until exit, even when the same manager is entered twice.
#[pyclass(frozen)]
struct Scope {
    parent: Py<PyAny>,
    setups: Py<PyList>,
    teardowns: Py<PyList>,
    work: Py<PyList>,
}

fn marked(task: &Obj<'_>, flag: &str) -> PyResult<bool> {
    task.getattr(flag)?.is_truthy()
}

fn boundary<'p>(tasks: &Bound<'p, PyList>, setup: bool) -> PyResult<Bound<'p, PyList>> {
    let py = tasks.py();
    let (direction, flag) = if setup {
        ("downstream_list", "is_teardown")
    } else {
        ("upstream_list", "is_setup")
    };
    let mut seen = std::collections::HashSet::new();
    let mut level = Vec::new();
    for task in tasks.iter() {
        seen.insert(task.as_ptr());
        for item in task.getattr(direction)?.try_iter()? {
            level.push(item?);
        }
    }
    // Airflow searches both directions beyond the first hop. Stop at the
    // nearest matching layer and visit each operator at most once.
    let matches = PyList::empty(py);
    while !level.is_empty() {
        let mut next = Vec::new();
        for task in level {
            if !seen.insert(task.as_ptr()) {
                continue;
            }
            if marked(&task, flag)? {
                matches.append(task)?;
            } else {
                for side in ["upstream_list", "downstream_list"] {
                    for item in task.getattr(side)?.try_iter()? {
                        next.push(item?);
                    }
                }
            }
        }
        if !matches.is_empty() {
            break;
        }
        level = next;
    }
    Ok(matches)
}

fn connect(before: &Bound<'_, PyList>, after: &Bound<'_, PyList>) -> PyResult<()> {
    if before.is(after) {
        return Ok(());
    }
    for task in before.iter() {
        for successor in after.iter() {
            if !task.is(&successor) {
                task.call_method1("set_downstream", (successor,))?;
            }
        }
    }
    Ok(())
}

impl Scope {
    fn finish(&self, py: Python<'_>) -> PyResult<()> {
        let setups = self.setups.bind(py);
        let teardowns = self.teardowns.bind(py);
        let work = PyList::empty(py);
        let roots = PyList::empty(py);
        let leaves = PyList::empty(py);
        for task in self.work.bind(py).iter() {
            // A task can be marked after construction with as_setup/as_teardown.
            if marked(&task, "is_setup")? || marked(&task, "is_teardown")? {
                continue;
            }
            if !task.getattr("upstream_list")?.is_truthy()? {
                roots.append(&task)?;
            }
            if !task.getattr("downstream_list")?.is_truthy()? {
                leaves.append(&task)?;
            }
            work.append(task)?;
        }
        if !work.is_empty() {
            if roots.is_empty() {
                roots.append(work.get_item(0)?)?;
            }
            if leaves.is_empty() {
                leaves.append(work.get_item(work.len() - 1)?)?;
            }
            connect(setups, &roots)?;
            connect(&leaves, teardowns)?;
        }
        if !self.parent.is_none(py) {
            let outer = self.parent.bind(py).cast::<Scope>()?.get();
            connect(outer.setups.bind(py), setups)?;
            connect(teardowns, outer.teardowns.bind(py))?;
        }
        Ok(())
    }
}

#[pymethods]
impl SetupTeardownContext {
    #[classattr]
    fn _scope(py: Python<'_>) -> PyResult<Obj<'_>> {
        py.import("contextvars")?
            .call_method1("ContextVar", ("setup_teardown",))
    }

    #[staticmethod]
    fn add_task(task: Obj<'_>) -> PyResult<()> {
        let py = task.py();
        if current(py)?.is_none() {
            return Err(error(
                py,
                "Cannot add task to context outside the context manager.",
            )?);
        }
        let plain = py
            .import("airflow.sdk.definitions.xcom_arg")?
            .getattr("PlainXComArg")?;
        Self::update_context_map(if task.is_instance(&plain)? {
            task.getattr("operator")?
        } else {
            task
        })
    }
}

impl SetupTeardownContext {
    pub(crate) fn enter(operator: Obj<'_>) -> PyResult<Obj<'_>> {
        let py = operator.py();
        let tasks = if let Ok(list) = operator.cast::<PyList>() {
            list.get_slice(0, list.len())
        } else {
            PyList::new(py, [operator])?
        };
        let setup = marked(&tasks.get_item(0)?, "is_setup")?;
        for task in tasks.iter() {
            if marked(&task, "is_setup")? != setup {
                return Err(pyo3::exceptions::PyValueError::new_err(
                    "All tasks in the list must be either setup or teardown tasks",
                ));
            }
        }
        let peers = boundary(&tasks, setup)?;
        let (mut setups, mut teardowns) = if setup {
            (tasks, peers)
        } else {
            (peers, tasks)
        };
        // A one-sided manager only replaces its own side of the outer scope.
        let parent = current(py)?;
        if !parent.is_none() {
            let outer = parent.cast::<Scope>()?.get();
            if setups.is_empty() {
                setups = outer.setups.bind(py).clone();
            }
            if teardowns.is_empty() {
                teardowns = outer.teardowns.bind(py).clone();
            }
        }
        let scope = Scope {
            parent: parent.unbind(),
            setups: setups.unbind(),
            teardowns: teardowns.unbind(),
            work: PyList::empty(py).unbind(),
        };
        stack(py)?.call_method1("set", (scope,))?;
        Ok(py.get_type::<Self>().into_any())
    }

    pub(crate) fn update_context_map(task: Obj<'_>) -> PyResult<()> {
        let py = task.py();
        let state = current(py)?;
        if state.is_none() || marked(&task, "is_setup")? || marked(&task, "is_teardown")? {
            return Ok(());
        }
        let old = state.cast::<Scope>()?.get();
        let previous = old.work.bind(py);
        let work = previous.get_slice(0, previous.len());
        work.append(task)?;
        let new = Scope {
            parent: old.parent.clone_ref(py),
            setups: old.setups.clone_ref(py),
            teardowns: old.teardowns.clone_ref(py),
            work: work.unbind(),
        };
        stack(py)?.call_method1("set", (new,))?;
        Ok(())
    }

    pub(crate) fn exit(py: Python<'_>) -> PyResult<()> {
        let state = current(py)?;
        let scope = state.cast::<Scope>()?.get();
        // Restore first so a rejected edge cannot leak this scope.
        stack(py)?.call_method1("set", (scope.parent.bind(py),))?;
        scope.finish(py)
    }
}

#[pyfunction]
fn enter(task: Obj<'_>) -> PyResult<Obj<'_>> {
    if !task.getattr("is_setup")?.is_truthy()? && !task.getattr("is_teardown")?.is_truthy()? {
        return Err(pyo3::exceptions::PyRuntimeError::new_err(
            "Only setup/teardown tasks can be used as context managers.",
        ));
    }
    SetupTeardownContext::enter(task)
}

#[pyfunction]
fn exit(task: Obj<'_>, _kind: Obj<'_>, _value: Obj<'_>, _trace: Obj<'_>) -> PyResult<()> {
    SetupTeardownContext::exit(task.py())
}

pub(crate) fn install_operator_context(
    m: &Bound<'_, PyModule>,
    ns: &Bound<'_, pyo3::types::PyDict>,
    method: &Obj<'_>,
) -> PyResult<()> {
    ns.set_item("__enter__", method.call1((wrap_pyfunction!(enter, m)?,))?)?;
    ns.set_item("__exit__", method.call1((wrap_pyfunction!(exit, m)?,))?)
}
