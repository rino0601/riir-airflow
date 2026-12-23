pub mod task_group;
use pyo3::{
    exceptions::{PyAttributeError, PyTypeError},
    prelude::*,
    types::{PyDict, PyList, PyTuple},
};

pub const MODULE_PATH: &str = "airflow.sdk.definitions.decorators";

#[pyclass(dict, subclass, module = "airflow.sdk.definitions.decorators")]
struct TaskDecoratorCollection;

#[pymethods]
impl TaskDecoratorCollection {
    #[new]
    fn new() -> Self {
        Self
    }

    fn __getattr__<'py>(slf: &Bound<'py, Self>, name: &str) -> PyResult<Bound<'py, PyAny>> {
        let py = slf.py();
        if name.starts_with("__") {
            let class = slf.get_type().name()?;
            return Err(PyAttributeError::new_err(format!(
                "{class} has no attribute {}",
                name.into_pyobject(py)?.repr()?
            )));
        }
        let decorators = py
            .import(MODULE_PATH)?
            .getattr("ProvidersManagerTaskRuntime")?
            .call0()?
            .getattr("taskflow_decorators")?;
        if !decorators.contains(name)? {
            return Err(PyAttributeError::new_err(format!(
                "task decorator {} not found",
                name.into_pyobject(py)?.repr()?
            )));
        }
        decorators.get_item(name)
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn __call__<'py>(
        slf: &Bound<'py, Self>,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        Self::__getattr__(slf, "python")?.call(args, kwargs)
    }
}

#[pyfunction]
fn result(t: Bound<'_, PyAny>) -> PyResult<Bound<'_, PyAny>> {
    if !t
        .py()
        .import(crate::compat::python::sdk::bases::decorator::MODULE_PATH)?
        .call_method1("is_decorated_task", (&t,))?
        .is_truthy()?
    {
        return Err(PyTypeError::new_err(
            "@result must be used on top of a @task-decorated function",
        ));
    }
    t.setattr("returns_dag_result", true)?;
    Ok(t)
}

#[pyfunction]
fn initialize(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let base = py.import(crate::compat::python::sdk::bases::decorator::MODULE_PATH)?;
    for name in ["TaskDecorator", "is_decorated_task"] {
        m.add(name, base.getattr(name)?)?;
    }
    m.add(
        "dag",
        py.import("airflow.sdk.definitions.dag")?.getattr("dag")?,
    )?;
    let condition = py.import(condition::MODULE_PATH)?;
    let setup = py.import(setup_teardown::MODULE_PATH)?;
    for (name, alias) in [("setup_task", "setup"), ("teardown_task", "teardown")] {
        let function = setup.getattr(name)?;
        m.add(name, &function)?;
        m.add(alias, function)?;
    }
    m.add(
        "task_group",
        py.import(task_group::MODULE_PATH)?.getattr("task_group")?,
    )?;
    m.add(
        "ProvidersManagerTaskRuntime",
        py.import("airflow.sdk.providers_manager_runtime")?
            .getattr("ProvidersManagerTaskRuntime")?,
    )?;
    let class = py.get_type::<TaskDecoratorCollection>();
    for name in ["run_if", "skip_if"] {
        let function = condition.getattr(name)?;
        m.add(name, &function)?;
        class.setattr(
            name,
            py.import("builtins")?
                .call_method1("staticmethod", (function,))?,
        )?;
    }
    m.add_class::<TaskDecoratorCollection>()?;
    m.add("task", class.call0()?)?;
    m.add_function(wrap_pyfunction!(result, m)?)?;
    m.setattr(
        "__all__",
        PyList::new(
            py,
            [
                "TaskDecorator",
                "TaskDecoratorCollection",
                "dag",
                "result",
                "task",
                "task_group",
                "setup",
                "teardown",
            ],
        )?,
    )
}

pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let m = PyModule::new(py, MODULE_PATH)?;
    m.add("_riir_exec_module", wrap_pyfunction!(initialize, &m)?)?;
    Ok(m)
}

pub mod condition {
    use pyo3::{
        exceptions::PyTypeError,
        prelude::*,
        types::{PyList, PyTuple},
    };

    pub const MODULE_PATH: &str = "airflow.sdk.definitions.decorators.condition";

    #[pyclass(module = "airflow.sdk.definitions.decorators.condition")]
    struct Condition {
        predicate: Py<PyAny>,
        message: Py<PyAny>,
        run_if: bool,
    }

    #[pymethods]
    impl Condition {
        fn __call__<'py>(
            slf: &Bound<'py, Self>,
            task: Bound<'py, PyAny>,
        ) -> PyResult<Bound<'py, PyAny>> {
            let py = task.py();
            let base = py.import(crate::compat::python::sdk::bases::decorator::MODULE_PATH)?;
            if !task.is_instance(&base.getattr("_TaskDecorator")?)? {
                let name = if slf.borrow().run_if {
                    "run_if"
                } else {
                    "skip_if"
                };
                return Err(PyTypeError::new_err(format!(
                    "{name} can only be used with task. decorate with @task before @{name}."
                )));
            }
            let kwargs = task.getattr("kwargs")?;
            let previous = kwargs.call_method1("get", ("pre_execute",))?;
            let hook = PreExecute {
                condition: slf.clone().unbind(),
                previous: previous.unbind(),
            };
            kwargs.set_item("pre_execute", hook)?;
            Ok(task)
        }
    }

    // Airflow serializes functools.partial by inspecting the wrapped function's
    // Python source, which native methods cannot provide.
    #[pyclass(module = "airflow.sdk.definitions.decorators.condition")]
    struct PreExecute {
        condition: Py<Condition>,
        previous: Py<PyAny>,
    }

    #[pymethods]
    impl PreExecute {
        // DAG subsets share the hook and its captured callables, like Python functions.
        fn __deepcopy__(slf: Py<Self>, _memo: &Bound<'_, PyAny>) -> Py<Self> {
            slf
        }

        fn __call__(&self, context: &Bound<'_, PyAny>) -> PyResult<()> {
            let py = context.py();
            let previous = self.previous.bind(py);
            if !previous.is_none() {
                previous.call1((context,))?;
            }
            let condition = self.condition.borrow(py);
            let result = condition.predicate.bind(py).call1((context,))?;
            let mut message = condition.message.bind(py).clone();
            let decision = if result.is_instance_of::<PyTuple>() {
                let (decision, custom): (Bound<'_, PyAny>, Bound<'_, PyAny>) = result.extract()?;
                if custom.is_truthy()? {
                    message = custom;
                }
                decision
            } else {
                result
            };
            if decision.is_truthy()? != condition.run_if {
                let exception = py
                    .import("airflow.sdk.exceptions")?
                    .getattr("AirflowSkipException")?;
                return Err(PyErr::from_value(exception.call1((message,))?));
            }
            Ok(())
        }
    }

    fn decorate(
        condition: Py<PyAny>,
        skip_message: Option<Bound<'_, PyAny>>,
        run_if: bool,
        py: Python<'_>,
    ) -> PyResult<Condition> {
        let message = match skip_message {
            Some(message) if message.is_truthy()? => message.unbind(),
            _ => "Task was skipped due to condition."
                .into_pyobject(py)?
                .into_any()
                .unbind(),
        };
        Ok(Condition {
            predicate: condition,
            message,
            run_if,
        })
    }

    #[pyfunction(signature = (condition, skip_message=None))]
    fn run_if(
        py: Python<'_>,
        condition: Py<PyAny>,
        skip_message: Option<Bound<'_, PyAny>>,
    ) -> PyResult<Condition> {
        decorate(condition, skip_message, true, py)
    }

    #[pyfunction(signature = (condition, skip_message=None))]
    fn skip_if(
        py: Python<'_>,
        condition: Py<PyAny>,
        skip_message: Option<Bound<'_, PyAny>>,
    ) -> PyResult<Condition> {
        decorate(condition, skip_message, false, py)
    }

    pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
        let m = PyModule::new(py, MODULE_PATH)?;
        m.add_function(wrap_pyfunction!(run_if, &m)?)?;
        m.add_function(wrap_pyfunction!(skip_if, &m)?)?;
        m.add("__all__", PyList::new(py, ["run_if", "skip_if"])?)?;
        Ok(m)
    }
}

pub mod setup_teardown {
    use pyo3::{
        prelude::*,
        types::{PyDict, PyFunction, PyList},
    };

    pub const MODULE_PATH: &str = "airflow.sdk.definitions.decorators.setup_teardown";
    type Obj<'py> = Bound<'py, PyAny>;

    fn error(py: Python<'_>, message: &str) -> PyResult<PyErr> {
        Ok(PyErr::from_value(
            py.import("airflow.sdk.exceptions")?
                .getattr("AirflowException")?
                .call1((message,))?,
        ))
    }

    fn task(func: Obj<'_>) -> PyResult<Obj<'_>> {
        let py = func.py();
        if func.is_instance_of::<PyFunction>() {
            return py
                .import("airflow.providers.standard.decorators.python")?
                .call_method1("python_task", (func,));
        }
        if func.is_instance(
            &py.import(super::task_group::MODULE_PATH)?
                .getattr("_TaskGroupFactory")?,
        )? {
            return Err(error(
                py,
                "Task groups cannot be marked as setup or teardown.",
            )?);
        }
        Ok(func)
    }

    #[pyfunction]
    fn setup_task(func: Obj<'_>) -> PyResult<Obj<'_>> {
        let task = task(func)?;
        task.setattr("is_setup", true)?;
        Ok(task)
    }

    #[pyfunction]
    fn teardown(on_failure_fail_dagrun: bool, func: Obj<'_>) -> PyResult<Obj<'_>> {
        let task = task(func)?;
        task.setattr("is_teardown", true)?;
        task.setattr("on_failure_fail_dagrun", on_failure_fail_dagrun)?;
        Ok(task)
    }

    #[pyfunction(signature=(_func=None, *, on_failure_fail_dagrun=false))]
    fn teardown_task<'py>(
        py: Python<'py>,
        _func: Option<Obj<'py>>,
        on_failure_fail_dagrun: bool,
    ) -> PyResult<Obj<'py>> {
        if let Some(func) = _func {
            return teardown(on_failure_fail_dagrun, func);
        }
        py.import("functools")?.call_method1(
            "partial",
            (wrap_pyfunction!(teardown, py)?, on_failure_fail_dagrun),
        )
    }

    pub const CONTEXT_PATH: &str = "airflow.sdk.definitions._internal.setup_teardown";

    pub fn context_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
        let m = PyModule::new(py, CONTEXT_PATH)?;
        m.add_class::<SetupTeardownContext>()?;
        Ok(m)
    }

    pub(crate) fn context(py: Python<'_>) -> PyResult<Obj<'_>> {
        // A provider imported before activation already holds the SDK class.
        py.import(CONTEXT_PATH)?.getattr("SetupTeardownContext")
    }

    #[pyclass(module = "airflow.sdk.definitions._internal.setup_teardown")]
    struct SetupTeardownContext;

    #[pyclass]
    struct Active;

    #[pymethods]
    impl Active {
        fn __get__(
            &self,
            py: Python<'_>,
            _instance: Option<Obj<'_>>,
            _owner: Option<Obj<'_>>,
        ) -> PyResult<bool> {
            Ok(!current(py)?.is_none())
        }
    }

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
        fn active() -> Active {
            Active
        }

        #[classattr]
        fn _scope(py: Python<'_>) -> PyResult<Obj<'_>> {
            py.import("contextvars")?
                .call_method1("ContextVar", ("setup_teardown",))
        }

        #[staticmethod]
        fn push_setup_teardown_task(operator: Obj<'_>) -> PyResult<()> {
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
            Ok(())
        }

        #[staticmethod]
        fn update_context_map(task: Obj<'_>) -> PyResult<()> {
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

        #[staticmethod]
        fn set_work_task_roots_and_leaves(py: Python<'_>) -> PyResult<()> {
            let state = current(py)?;
            let scope = state.cast::<Scope>()?.get();
            // Restore first so a rejected edge cannot leak this scope.
            stack(py)?.call_method1("set", (scope.parent.bind(py),))?;
            scope.finish(py)
        }
    }
    #[pyfunction]
    fn init(slf: Obj<'_>, tasks: Obj<'_>) -> PyResult<()> {
        slf.setattr("tasks", &tasks)?;
        slf.py()
            .get_type::<PyList>()
            .call_method1("__init__", (&slf, tasks))?;
        Ok(())
    }

    #[pyfunction]
    fn enter(slf: Obj<'_>) -> PyResult<Obj<'_>> {
        let py = slf.py();
        let base = py
            .import(crate::compat::python::sdk::bases::operator::MODULE_PATH)?
            .getattr("BaseOperator")?;
        let operators = PyList::empty(py);
        let references = PyList::empty(py);
        for item in slf.getattr("tasks")?.try_iter()? {
            let item = item?;
            let op = if item.is_instance(&base)? {
                operators.append(&item)?;
                item
            } else {
                let op = item.getattr("operator")?;
                references.append(&op)?;
                op
            };
            if !op.getattr("is_setup")?.is_truthy()? && !op.getattr("is_teardown")?.is_truthy()? {
                return Err(error(
                    py,
                    "Only setup/teardown tasks can be used as context managers.",
                )?);
            }
        }
        // Airflow uses XComArg operators only when no operators were supplied directly.
        let tasks = if operators.is_empty() {
            references
        } else {
            operators
        };
        let ctx = context(py)?;
        ctx.call_method1("push_setup_teardown_task", (tasks,))?;
        Ok(ctx)
    }

    #[pyfunction]
    fn exit(slf: Obj<'_>, exc_type: Obj<'_>, exc_val: Obj<'_>, exc_tb: Obj<'_>) -> PyResult<()> {
        let _ = (exc_type, exc_val, exc_tb);
        context(slf.py())?.call_method0("set_work_task_roots_and_leaves")?;
        Ok(())
    }

    pub fn module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
        let m = PyModule::new(py, MODULE_PATH)?;
        m.add_function(wrap_pyfunction!(setup_task, &m)?)?;
        m.add_function(wrap_pyfunction!(teardown_task, &m)?)?;
        let ns = PyDict::new(py);
        ns.set_item("__module__", MODULE_PATH)?;
        let method = py.import("functools")?.getattr("partialmethod")?;
        for (name, function) in [
            ("__init__", wrap_pyfunction!(init, &m)?),
            ("__enter__", wrap_pyfunction!(enter, &m)?),
            ("__exit__", wrap_pyfunction!(exit, &m)?),
        ] {
            ns.set_item(name, method.call1((function,))?)?;
        }
        let wrapper = py
            .import("builtins")?
            .call_method1("type", ("ContextWrapper", (py.get_type::<PyList>(),), ns))?;
        m.add("ContextWrapper", &wrapper)?;
        m.add("context_wrapper", wrapper)?;
        Ok(m)
    }
}
