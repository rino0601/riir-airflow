//
// Licensed to the Apache Software Foundation (ASF) under one
// or more contributor license agreements.  See the NOTICE file
// distributed with this work for additional information
// regarding copyright ownership.  The ASF licenses this file
// to you under the Apache License, Version 2.0 (the
// "License"); you may not use this file except in compliance
// with the License.  You may obtain a copy of the License at
//
//   http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing,
// software distributed under the License is distributed on an
// "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY
// KIND, either express or implied.  See the License for the
// specific language governing permissions and limitations
// under the License.

use pyo3::call::PyCallArgs;
use pyo3::exceptions::{
    PyAttributeError, PyBaseException, PyDeprecationWarning, PyException, PyImportError,
    PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyCFunction, PyDict, PyList, PyString, PyTuple, PyType};

use crate::compat::python::sdk::exceptions::{_exception_path, format_message};

pub const MODULE_PATH: &str = "airflow.exceptions";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

#[pyfunction(name = "__str__")]
fn _duplicate_dag_message<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        error.py(),
        "Ignoring DAG {} from {} - also found in {}",
        (
            error.getattr("dag_id")?,
            error.getattr("incoming")?,
            error.getattr("existing")?,
        ),
    )
}

fn _duplicate_run_message<'py>(dag_run: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        dag_run.py(),
        "A DAG Run already exists for DAG {} with run id {}",
        (dag_run.getattr("dag_id")?, dag_run.getattr("run_id")?),
    )
}

#[pyfunction(name = "__str__")]
fn _syntax_message<'py>(error: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        error.py(),
        "{}. Line number: {!s},",
        (error.getattr("message")?, error.getattr("line_no")?),
    )
}

fn _parse_message<'py>(
    error: &Bound<'py, PyAny>,
    is_tty: &Bound<'py, PyAny>,
    prepare_code_snippet: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyString>> {
    let py = error.py();
    let file_path = error.getattr("file_path")?;
    let parts = PyList::empty(py);
    parts.append(format_message(
        py,
        "{}\nFilename: {}\n\n",
        (error.getattr("msg")?, &file_path),
    )?)?;
    for (index, parse_error) in error.getattr("parse_errors")?.try_iter()?.enumerate() {
        let parse_error = parse_error?;
        parts.append(format_message(
            py,
            "==================== Parse error {:3} ====================\n{}\n",
            (index + 1, parse_error.getattr("message")?),
        )?)?;
        let line = parse_error.getattr("line_no")?;
        if line.is_truthy()? {
            parts.append(format_message(py, "Line number:  {}\n", (&line,))?)?;
            if is_tty.call0()?.is_truthy()? {
                let snippet = prepare_code_snippet.call1((&file_path, line))?;
                parts.append(format_message(py, "\n{}\n", (snippet,))?)?;
            }
        }
    }
    Ok(PyString::new(py, "")
        .call_method1("join", (parts,))?
        .cast_into()?)
}

fn _result_error_message<'py>(cause: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    format_message(
        cause.py(),
        concat!(
            "Error deserializing result. Note that result deserialization ",
            "is not supported across major Python versions. Cause: {!s}"
        ),
        (cause,),
    )
}

fn _deserialization_message<'py>(
    dag_id: &Bound<'py, PyAny>,
    message: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = dag_id.py();
    if message.is_truthy()? {
        Ok(message.clone())
    } else if dag_id.is_none() {
        Ok(PyString::new(py, "Missing Dag ID in serialized Dag").into_any())
    } else {
        Ok(format_message(
            py,
            "An unexpected error occurred while trying to deserialize Dag '{}'",
            (dag_id,),
        )?
        .into_any())
    }
}

fn _deprecated_target<'py>(name: &Bound<'py, PyString>) -> PyResult<Bound<'py, PyString>> {
    if matches!(
        name.to_cow().as_deref(),
        Ok("AirflowDagCycleException"
            | "AirflowFailException"
            | "AirflowInactiveAssetInInletOrOutletException"
            | "AirflowSensorTimeout"
            | "AirflowSkipException"
            | "AirflowTaskTerminated"
            | "AirflowTaskTimeout"
            | "DagRunTriggerException"
            | "DownstreamTasksSkipped"
            | "DuplicateTaskIdFound"
            | "FailFastDagInvalidTriggerRule"
            | "ParamValidationError"
            | "TaskAlreadyInTaskGroup"
            | "TaskDeferralError"
            | "TaskDeferralTimeout"
            | "TaskDeferred"
            | "XComNotFound")
    ) {
        return format_message(name.py(), "airflow.sdk.exceptions.{}", (name,));
    }
    let message = format_message(
        name.py(),
        "module 'airflow.exceptions' has no attribute '{}'",
        (name,),
    )?;
    Err(PyErr::from_value(
        name.py().get_type::<PyAttributeError>().call1((message,))?,
    ))
}

fn init_base<'py>(
    instance: &Bound<'py, PyAny>,
    defining_class: &str,
    args: impl PyCallArgs<'py>,
) -> PyResult<()> {
    let py = instance.py();
    let class = py.import(MODULE_PATH)?.getattr(defining_class)?;
    let parent = py
        .import("builtins")?
        .getattr("super")?
        .call1((class, instance))?;
    parent.getattr("__init__")?.call1(args)?;
    Ok(())
}

#[pyfunction(name = "__init__")]
fn duplicate_dag_init<'py>(
    slf: &Bound<'py, PyAny>,
    dag_id: &Bound<'py, PyAny>,
    incoming: &Bound<'py, PyAny>,
    existing: &Bound<'py, PyAny>,
) -> PyResult<()> {
    init_base(
        slf,
        "AirflowDagDuplicatedIdException",
        (dag_id, incoming, existing),
    )?;
    slf.setattr("dag_id", dag_id)?;
    slf.setattr("incoming", incoming)?;
    slf.setattr("existing", existing)
}

#[pyfunction(name = "__init__")]
fn duplicate_run_init<'py>(slf: &Bound<'py, PyAny>, dag_run: &Bound<'py, PyAny>) -> PyResult<()> {
    init_base(
        slf,
        "DagRunAlreadyExists",
        (_duplicate_run_message(dag_run)?,),
    )?;
    slf.setattr("dag_run", dag_run)
}

#[pyfunction(name = "serialize")]
fn duplicate_run_serialize<'py>(
    slf: &Bound<'py, PyAny>,
) -> PyResult<(
    Bound<'py, PyString>,
    Bound<'py, PyTuple>,
    Bound<'py, PyDict>,
)> {
    let py = slf.py();
    let dag_run = slf.getattr("dag_run")?;
    let fields = PyDict::new(py);
    for field in ["state", "dag_id", "run_id", "run_type"] {
        fields.set_item(field, dag_run.getattr(field)?)?;
    }
    // Rebuild the ORM object because the original may be detached.
    let copy = py
        .import("airflow.models")?
        .getattr("DagRun")?
        .call((), Some(&fields))?;
    copy.setattr("id", dag_run.getattr("id")?)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("dag_run", copy)?;
    Ok((_exception_path(slf)?, PyTuple::empty(py), kwargs))
}

#[pyfunction(name = "__init__")]
fn file_parse_init<'py>(
    slf: &Bound<'py, PyAny>,
    msg: &Bound<'py, PyAny>,
    file_path: &Bound<'py, PyAny>,
    parse_errors: &Bound<'py, PyAny>,
) -> PyResult<()> {
    init_base(slf, "AirflowFileParseException", (msg,))?;
    slf.setattr("msg", msg)?;
    slf.setattr("file_path", file_path)?;
    slf.setattr("parse_errors", parse_errors)
}

#[pyfunction(name = "__str__")]
fn file_parse_str<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    let py = slf.py();
    let snippet = py
        .import("airflow.utils.code_utils")?
        .getattr("prepare_code_snippet")?;
    let is_tty = py.import("airflow.utils.platform")?.getattr("is_tty")?;
    _parse_message(slf, &is_tty, &snippet)
}

#[pyfunction(name = "__str__")]
fn result_error_str<'py>(slf: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    _result_error_message(&slf.getattr("__cause__")?)
}

#[pyfunction(name = "__init__", signature = (slf, dag_id=None, message=None))]
fn deserialization_init<'py>(
    slf: &Bound<'py, PyAny>,
    dag_id: Option<&Bound<'py, PyAny>>,
    message: Option<&Bound<'py, PyAny>>,
) -> PyResult<()> {
    let none = slf.py().None().into_bound(slf.py());
    let dag_id = dag_id.unwrap_or(&none);
    slf.setattr("dag_id", dag_id)?;
    let message = _deserialization_message(dag_id, message.unwrap_or(&none))?;
    init_base(slf, "DeserializationError", (message,))
}

/// Provide backward compatibility for moved exceptions.
#[pyfunction]
fn __getattr__<'py>(name: &Bound<'py, PyString>) -> PyResult<Bound<'py, PyAny>> {
    let py = name.py();
    let target = _deprecated_target(name)?;
    let warning = py.import("airflow")?.getattr("DeprecatedImportWarning")?;
    let message = format_message(
        py,
        "airflow.exceptions.{} is deprecated and will be removed in a future version. Use {} instead.",
        (name, &target),
    )?;
    // The Rust callback adds no Python frame.
    py.import("warnings")?
        .call_method1("warn", (message, warning, 1))?;
    crate::compat::objects::loader(py)?.call_method1("import_string", (target,))
}

// Native functions do not implement the descriptor protocol for instance methods.
#[pyclass(module = "airflow.exceptions")]
struct ExceptionMethod {
    function: Py<PyCFunction>,
}

#[pymethods]
impl ExceptionMethod {
    fn __get__<'py>(
        &self,
        py: Python<'py>,
        instance: Option<&Bound<'py, PyAny>>,
        _owner: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let function = self.function.bind(py);
        match instance {
            Some(instance) => py
                .import("types")?
                .getattr("MethodType")?
                .call1((function, instance)),
            None => Ok(function.as_any().clone()),
        }
    }
}

fn exception_method(function: Bound<'_, PyCFunction>) -> PyResult<Bound<'_, ExceptionMethod>> {
    let py = function.py();
    Bound::new(
        py,
        ExceptionMethod {
            function: function.unbind(),
        },
    )
}

fn add_exception<'py>(
    module: &Bound<'py, PyModule>,
    name: &str,
    base: &Bound<'py, PyAny>,
    doc: &str,
    namespace: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    namespace.set_item("__module__", MODULE_PATH)?;
    namespace.set_item("__doc__", doc)?;
    let class = module
        .py()
        .get_type::<PyType>()
        .call1((name, (base,), namespace))?;
    module.add(name, &class)?;
    Ok(class)
}

fn warning_fields(namespace: &Bound<'_, PyDict>, field: &str) -> PyResult<()> {
    let py = namespace.py();
    let annotations = PyDict::new(py);
    annotations.set_item(field, "str | None")?;
    namespace.set_item("__annotations__", annotations)?;
    namespace.set_item(field, py.None())
}

// Stock Airflow loads configuration while its exception imports are still pending.
pub(super) fn config_exception(py: Python<'_>) -> PyResult<&Bound<'_, PyType>> {
    static ERROR: PyOnceLock<Py<PyType>> = PyOnceLock::new();
    Ok(ERROR
        .get_or_try_init(py, || {
            PyErr::new_type(
                py,
                c"airflow.exceptions.AirflowConfigException",
                Some(c"Raise when there is a configuration problem."),
                None,
                None,
            )
        })?
        .bind(py))
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.add("AirflowConfigException", config_exception(py)?)?;

    module.add("__doc__", "Exceptions used by Airflow.")?;
    let sdk = py.import("airflow.sdk.exceptions")?;
    for name in [
        "AirflowException",
        "AirflowNotFoundException",
        "AirflowOptionalProviderFeatureException",
        "AirflowRescheduleException",
        "AirflowTimetableInvalid",
        "NodeNotFound",
        "ParamValidationError",
        "TaskNotFound",
    ] {
        module.add(name, sdk.getattr(name)?)?;
    }
    let airflow_exception = sdk.getattr("AirflowException")?;
    let not_found = sdk.getattr("AirflowNotFoundException")?;
    let base_exception = py.get_type::<PyBaseException>();
    let exception = py.get_type::<PyException>();
    let value_error = py.get_type::<PyValueError>();
    let deprecation_warning = py.get_type::<PyDeprecationWarning>();
    let bad_request_status = py
        .import("http")?
        .getattr("HTTPStatus")?
        .getattr("BAD_REQUEST")?;
    macro_rules! method {
        ($namespace:expr, $name:literal, $function:ident) => {
            $namespace.set_item(
                $name,
                exception_method(wrap_pyfunction!($function, module)?)?,
            )?
        };
    }
    for (name, doc) in [
        (
            "InvalidStatsNameException",
            "Raise when name of the stats is invalid.",
        ),
        (
            "AirflowClusterPolicyViolation",
            "Raise when there is a violation of a Cluster Policy in DAG definition.",
        ),
        (
            "AirflowClusterPolicySkipDag",
            "Raise when skipping dag is needed in Cluster Policy.",
        ),
        (
            "AirflowClusterPolicyError",
            "Raise for a Cluster Policy other than AirflowClusterPolicyViolation or AirflowClusterPolicySkipDag.",
        ),
        (
            "SerializationError",
            "A problem occurred when trying to serialize something.",
        ),
        (
            "AirflowUnsupportedFileTypeException",
            "Raise when a file type is not supported.",
        ),
        (
            "ConnectionNotUnique",
            "Raise when multiple values are found for the same connection ID.",
        ),
        (
            "VariableNotUnique",
            "Raise when multiple values are found for the same variable name.",
        ),
        (
            "DagRunTypeNotAllowed",
            "Raised when a Dag does not allow the requested run type.",
        ),
        (
            "AirflowClearRunningTaskException",
            "Raise when the user attempts to clear currently running tasks.",
        ),
    ] {
        add_exception(module, name, &airflow_exception, doc, &PyDict::new(py))?;
    }
    add_exception(
        module,
        "AirflowInternalRuntimeError",
        base_exception.as_any(),
        "Airflow Internal runtime error.\n\nIndicates that something really terrible happens during the Airflow execution.\n\n:meta private:",
        &PyDict::new(py),
    )?;
    for (name, doc) in [
        (
            "DagNotFound",
            "Raise when a DAG is not available in the system.",
        ),
        (
            "DagCodeNotFound",
            "Raise when a DAG code is not available in the system.",
        ),
        (
            "DagRunNotFound",
            "Raise when a DAG Run is not available in the system.",
        ),
        (
            "DagVersionNotFound",
            "Raised when a requested DagVersion is not found.",
        ),
        (
            "TaskInstanceNotFound",
            "Raise when a task instance is not available in the system.",
        ),
        (
            "PoolNotFound",
            "Raise when a Pool is not available in the system.",
        ),
    ] {
        add_exception(module, name, &not_found, doc, &PyDict::new(py))?;
    }
    for (name, doc) in [
        (
            "DagNotPartitionedError",
            "Raise when a partition_key is supplied for a Dag that is not partitioned.",
        ),
        (
            "InvalidPartitionKeyError",
            "Raise when a partition_key value is invalid.\n\n1. empty or exceeds the maximum allowed length\n2. cannot be decoded to a partition_date by the timetable",
        ),
        (
            "UnknownExecutorException",
            "Raised when an attempt is made to load an executor which is not configured.",
        ),
    ] {
        add_exception(module, name, value_error.as_any(), doc, &PyDict::new(py))?;
    }
    add_exception(
        module,
        "NotMapped",
        exception.as_any(),
        "Raise if a task is neither mapped nor has any parent mapped groups.",
        &PyDict::new(py),
    )?;
    let namespace = PyDict::new(py);
    namespace.set_item("status_code", &bad_request_status)?;
    let bad_request = add_exception(
        module,
        "AirflowBadRequest",
        &airflow_exception,
        "Raise when the application or server cannot handle the request.",
        &namespace,
    )?;
    let namespace = PyDict::new(py);
    method!(namespace, "__init__", duplicate_dag_init);
    method!(namespace, "__str__", _duplicate_dag_message);
    add_exception(
        module,
        "AirflowDagDuplicatedIdException",
        &airflow_exception,
        "Raise when a DAG's ID is already used by another DAG.",
        &namespace,
    )?;
    let namespace = PyDict::new(py);
    method!(namespace, "__init__", duplicate_run_init);
    method!(namespace, "serialize", duplicate_run_serialize);
    add_exception(
        module,
        "DagRunAlreadyExists",
        &bad_request,
        "Raise when creating a DAG run for DAG which already has DAG run entry.",
        &namespace,
    )?;
    let namespace = PyDict::new(py);
    method!(namespace, "__init__", file_parse_init);
    method!(namespace, "__str__", file_parse_str);
    add_exception(
        module,
        "AirflowFileParseException",
        &airflow_exception,
        "Raises when connection or variable file can not be parsed.\n\n:param msg: The human-readable description of the exception\n:param file_path: A processed file that contains errors\n:param parse_errors: File syntax errors",
        &namespace,
    )?;
    let namespace = PyDict::new(py);
    warning_fields(&namespace, "deprecated_since")?;
    add_exception(
        module,
        "RemovedInAirflow4Warning",
        deprecation_warning.as_any(),
        "Issued for usage of deprecated features that will be removed in Airflow4.",
        &namespace,
    )?;
    let namespace = PyDict::new(py);
    warning_fields(&namespace, "deprecated_provider_since")?;
    add_exception(
        module,
        "AirflowProviderDeprecationWarning",
        deprecation_warning.as_any(),
        "Issued for usage of deprecated features of Airflow provider.",
        &namespace,
    )?;
    let namespace = PyDict::new(py);
    method!(namespace, "__str__", result_error_str);
    add_exception(
        module,
        "DeserializingResultError",
        value_error.as_any(),
        "Raised when an error is encountered while a pickling library deserializes a pickle file.",
        &namespace,
    )?;
    let namespace = PyDict::new(py);
    method!(namespace, "__init__", deserialization_init);
    add_exception(
        module,
        "DeserializationError",
        exception.as_any(),
        "Raised when a Dag cannot be deserialized.\n\nThis exception should be raised using exception chaining:\n`raise DeserializationError(dag_id) from original_exception`",
        &namespace,
    )?;

    let typing = py.import("typing")?;
    let forward_ref = typing.getattr("ForwardRef")?;
    let syntax_error = typing.getattr("NamedTuple")?.call1((
        "FileSyntaxError",
        [
            ("line_no", forward_ref.call1(("int | None",))?),
            ("message", forward_ref.call1(("str",))?),
        ],
    ))?;
    syntax_error.setattr("__module__", MODULE_PATH)?;
    syntax_error.setattr("__doc__", "Information about a single error in a file.")?;
    syntax_error.setattr(
        "__str__",
        exception_method(wrap_pyfunction!(_syntax_message, module)?)?,
    )?;
    module.add("FileSyntaxError", syntax_error)?;

    // Keep compatibility with providers that predate these exception classes.
    for (name, doc) in [
        (
            "PodMutationHookException",
            "Raised when exception happens during Pod Mutation Hook execution.",
        ),
        (
            "PodReconciliationError",
            "Raised when an error is encountered while trying to merge pod configs.",
        ),
    ] {
        let provider_class = match py.import("airflow.providers.cncf.kubernetes.exceptions") {
            Ok(provider) => match provider.getattr(name) {
                Ok(class) => Some(class),
                Err(error)
                    if error.is_instance_of::<PyAttributeError>(py)
                        || error.is_instance_of::<PyImportError>(py) =>
                {
                    None
                }
                Err(error) => return Err(error),
            },
            Err(error) if error.is_instance_of::<PyImportError>(py) => None,
            Err(error) => return Err(error),
        };
        if let Some(class) = provider_class {
            module.add(name, class)?;
        } else {
            add_exception(module, name, &airflow_exception, doc, &PyDict::new(py))?;
        }
    }
    module.add_function(wrap_pyfunction!(__getattr__, module)?)?;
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
