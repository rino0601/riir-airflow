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

use pyo3::exceptions::{PyAttributeError, PyTypeError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PyTuple};

pub const MODULE_PATH: &str = "airflow.sdk.types";

static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

fn key_fields<'py>(key: &Bound<'py, PyAny>) -> PyResult<[Bound<'py, PyAny>; 4]> {
    Ok([
        key.getattr("dag_id")?,
        key.getattr("task_id")?,
        key.getattr("run_id")?,
        key.getattr("map_index")?,
    ])
}

#[pyfunction]
fn primary<'py>(key: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyTuple>> {
    PyTuple::new(key.py(), key_fields(key)?)
}

#[pyfunction(pass_module)]
fn with_try_number<'py>(
    module: &Bound<'py, PyModule>,
    key: &Bound<'py, PyAny>,
    try_number: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let [dag_id, task_id, run_id, map_index] = key_fields(key)?;
    module
        .getattr("TaskInstanceKey")?
        .call1((dag_id, task_id, run_id, try_number, map_index))
}

#[pyfunction]
fn key<'py>(key: &Bound<'py, PyAny>) -> Bound<'py, PyAny> {
    key.clone()
}

#[pyfunction]
fn from_dict<'py>(
    cls: &Bound<'py, PyAny>,
    dictionary: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = cls.py();
    if let Ok(dictionary) = dictionary.cast_exact::<PyDict>() {
        return cls.call((), Some(dictionary));
    }

    // Expand mapping keys once, including for mappings that implement keys() without an ABC.
    let keys = dictionary.getattr("keys").map_err(|err| {
        if err.is_instance_of::<PyAttributeError>(py) {
            PyTypeError::new_err("TaskInstanceKey.from_dict requires a mapping")
        } else {
            err
        }
    })?;
    let keys = py.get_type::<PyList>().call1((keys.call0()?,))?;
    let kwargs = PyDict::new(py);
    for key in keys.try_iter()? {
        let key = key?;
        if kwargs.contains(&key)? {
            return Err(PyTypeError::new_err("duplicate keyword argument"));
        }
        kwargs.set_item(&key, dictionary.get_item(&key)?)?;
    }
    cls.call((), Some(&kwargs))
}

#[pyclass(dict, module = "airflow.sdk.types")]
struct SdkMethod {
    function: Option<Py<PyAny>>,
}

pub(crate) fn native_method<'py>(
    signature: &Bound<'py, PyAny>,
    function: Option<Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let method = Bound::new(
        signature.py(),
        SdkMethod {
            function: function.map(Bound::unbind),
        },
    )?;
    method.setattr("__signature__", signature)?;
    Ok(method.into_any())
}

#[pymethods]
impl SdkMethod {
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
        slf: &Bound<'py, Self>,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        if let Some(function) = &slf.borrow().function
            && kwargs.is_none()
        {
            return function.bind(args.py()).call(args, None);
        }
        let bound = slf
            .getattr("__signature__")?
            .call_method("bind", args, kwargs)?;
        match &slf.borrow().function {
            Some(function) => function.bind(args.py()).call(
                bound.getattr("args")?.cast_into::<PyTuple>()?,
                Some(&bound.getattr("kwargs")?.cast_into::<PyDict>()?),
            ),
            None => Ok(args.py().None().into_bound(args.py())),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum DefaultValue {
    Required,
    Null,
    EmptyString,
    False,
    MinusOne,
    Ellipsis,
    XcomReturnKey,
    NotSet,
}

pub(crate) struct Parameter<'a> {
    name: &'a str,
    annotation: Option<&'a str>,
    default: DefaultValue,
    kind: &'static str,
}

impl<'a> Parameter<'a> {
    pub(crate) const fn new(
        name: &'a str,
        annotation: Option<&'a str>,
        default: DefaultValue,
    ) -> Self {
        Self {
            name,
            annotation,
            default,
            kind: "POSITIONAL_OR_KEYWORD",
        }
    }

    pub(crate) const fn var_keyword(name: &'a str) -> Self {
        Self {
            kind: "VAR_KEYWORD",
            ..Self::new(name, None, DefaultValue::Required)
        }
    }

    pub(crate) const fn keyword_only(mut self) -> Self {
        self.kind = "KEYWORD_ONLY";
        self
    }
}

// Parameter declarations supply inspect metadata and validate calls to protocol stubs.
macro_rules! parameters {
    (
        $($name:ident $(: $annotation:literal)? $(= $default:ident)?),*
        $(; $($keyword:ident : $keyword_annotation:literal $(= $keyword_default:ident)?),+)?
        $(; **$extra:ident)?
        $(,)?
    ) => {
        &[
            $(parameters!(@parameter $name $(: $annotation)? $(= $default)?),)*
            $($(parameters!(@parameter $keyword : $keyword_annotation $(= $keyword_default)?).keyword_only(),)+)?
            $(Parameter::var_keyword(stringify!($extra)),)?
        ]
    };
    (@parameter $name:ident $(: $annotation:literal)? $(= $default:ident)?) => {
        Parameter::new(
            stringify!($name),
            parameters!(@annotation $($annotation)?),
            parameters!(@default $($default)?),
        )
    };
    (@annotation $annotation:literal) => { Some($annotation) };
    (@annotation) => { None };
    (@default $default:ident) => { DefaultValue::$default };
    (@default) => { DefaultValue::Required };
}

pub(crate) use parameters;

pub(crate) enum Binding {
    Instance,
    Property,
    Class,
    Static,
}

pub(crate) struct ClassNamespace<'py> {
    module: Bound<'py, PyModule>,
    pub(crate) namespace: Bound<'py, PyDict>,
    annotations: Bound<'py, PyDict>,
    name: &'static str,
}

impl<'py> ClassNamespace<'py> {
    pub(crate) fn new(
        module: &Bound<'py, PyModule>,
        name: &'static str,
        doc: &str,
    ) -> PyResult<Self> {
        let namespace = PyDict::new(module.py());
        let annotations = PyDict::new(module.py());
        namespace.set_item("__module__", module.name()?)?;
        namespace.set_item("__qualname__", name)?;
        namespace.set_item("__doc__", doc)?;
        namespace.set_item("__annotations__", &annotations)?;
        Ok(Self {
            module: module.clone(),
            namespace,
            annotations,
            name,
        })
    }

    pub(crate) fn fields(&self, fields: &[(&str, &str)]) -> PyResult<()> {
        for (name, annotation) in fields {
            self.annotations.set_item(name, annotation)?;
        }
        Ok(())
    }

    pub(crate) fn method(
        &self,
        name: &str,
        binding: Binding,
        parameters: &[Parameter<'_>],
        returns: Option<&str>,
        doc: Option<&str>,
        function: Option<Bound<'py, PyAny>>,
    ) -> PyResult<()> {
        let py = self.module.py();
        let inspect = py.import("inspect")?;
        let parameter_type = inspect.getattr("Parameter")?;
        let parameter_list = PyList::empty(py);
        let annotations = PyDict::new(py);
        for parameter in parameters {
            let options = PyDict::new(py);
            if let Some(annotation) = parameter.annotation {
                annotations.set_item(parameter.name, annotation)?;
                options.set_item("annotation", annotation)?;
            }
            let default = match parameter.default {
                DefaultValue::Required => parameter_type.getattr("empty")?,
                DefaultValue::Null => py.None().into_bound(py),
                DefaultValue::EmptyString => "".into_pyobject(py)?.into_any(),
                DefaultValue::False => false.into_pyobject(py)?.to_owned().into_any(),
                DefaultValue::MinusOne => (-1_i32).into_pyobject(py)?.into_any(),
                DefaultValue::Ellipsis => py.Ellipsis().into_bound(py),
                DefaultValue::XcomReturnKey => self
                    .module
                    .getattr("BaseXCom")?
                    .getattr("XCOM_RETURN_KEY")?,
                DefaultValue::NotSet => self.module.getattr("NOTSET")?,
            };
            options.set_item("default", default)?;
            let kind = parameter_type.getattr(parameter.kind)?;
            parameter_list.append(parameter_type.call((parameter.name, kind), Some(&options))?)?;
        }
        let options = PyDict::new(py);
        if let Some(returns) = returns {
            annotations.set_item("return", returns)?;
            options.set_item("return_annotation", returns)?;
        }
        let signature = inspect
            .getattr("Signature")?
            .call((parameter_list,), Some(&options))?;
        let method = native_method(&signature, function)?;
        let qualified_name = format!("{}.{name}", self.name);
        method.setattr("__name__", name)?;
        method.setattr("__qualname__", qualified_name)?;
        method.setattr("__module__", self.module.name()?)?;
        method.setattr("__doc__", doc)?;
        method.setattr("__annotations__", annotations)?;
        method.setattr("__globals__", self.module.dict())?;
        let builtins = py.import("builtins")?;
        let descriptor = match binding {
            Binding::Instance => method,
            Binding::Property => builtins.getattr("property")?.call1((method,))?,
            Binding::Class => builtins.getattr("classmethod")?.call1((method,))?,
            Binding::Static => builtins.getattr("staticmethod")?.call1((method,))?,
        };
        self.namespace.set_item(name, descriptor)
    }

    pub(crate) fn register(self, base: &Bound<'py, PyAny>) -> PyResult<()> {
        let module = self.module.clone();
        let name = self.name;
        module.add(name, self.build(base)?)
    }

    pub(crate) fn build(self, base: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        let py = self.module.py();
        // Resolve NamedTuple's non-type base exactly as a class declaration does.
        let original_bases = PyTuple::new(py, [base])?;
        let types = py.import("types")?;
        let bases = types.call_method1("resolve_bases", (&original_bases,))?;
        if !bases.is(&original_bases) {
            self.namespace.set_item("__orig_bases__", original_bases)?;
        }
        let prepared = types.call_method1("prepare_class", (self.name, &bases))?;
        let (metaclass, namespace, kwargs) =
            prepared.extract::<(Bound<'_, PyAny>, Bound<'_, PyDict>, Bound<'_, PyDict>)>()?;
        namespace.update(self.namespace.as_mapping())?;
        metaclass.call((self.name, bases, namespace), Some(&kwargs))
    }
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let typing = py.import("typing")?;
    let protocol = typing.getattr("Protocol")?;
    let named_tuple = typing.getattr("NamedTuple")?;
    module.add("uuid", py.import("uuid")?)?;
    module.add(
        "Iterable",
        py.import("collections.abc")?.getattr("Iterable")?,
    )?;
    for name in [
        "TYPE_CHECKING",
        "Any",
        "NamedTuple",
        "Protocol",
        "TypeAlias",
    ] {
        module.add(name, typing.getattr(name)?)?;
    }
    let weight_rule = py
        .import("airflow.sdk.api.datamodels._generated")?
        .getattr("WeightRule")?;
    module.add("WeightRule", &weight_rule)?;
    module.add(
        "BaseXCom",
        py.import("airflow.sdk.bases.xcom")?.getattr("BaseXCom")?,
    )?;
    let internal_types = py.import("airflow.sdk.definitions._internal.types")?;
    for name in ["NOTSET", "ArgNotSet"] {
        module.add(name, internal_types.getattr(name)?)?;
    }

    let class = ClassNamespace::new(
        module,
        "WeightRuleProtocol",
        "\n    Protocol for custom weight strategy instances.\n\n    Matches objects that implement get_weight(ti).\n    ",
    )?;
    class.method(
        "get_weight",
        Binding::Instance,
        parameters![
            self,
            ti: "SchedulerTaskInstance",
        ],
        Some("int"),
        Some("Return the priority weight for the task instance."),
        None,
    )?;
    class.register(&protocol)?;

    let weight_param = py
        .get_type::<pyo3::types::PyString>()
        .call_method1("__or__", (&weight_rule,))?
        .call_method1("__or__", (module.getattr("WeightRuleProtocol")?,))?;
    module.add("WeightRuleParam", weight_param)?;

    let class = ClassNamespace::new(
        module,
        "TaskInstanceKey",
        "Key used to identify task instance.",
    )?;
    class.fields(&[
        ("dag_id", "str"),
        ("task_id", "str"),
        ("run_id", "str"),
        ("try_number", "int"),
        ("map_index", "int"),
    ])?;
    class.namespace.set_item("try_number", 1)?;
    class.namespace.set_item("map_index", -1)?;
    class.method(
        "primary",
        Binding::Property,
        parameters![self],
        Some("tuple[str, str, str, int]"),
        Some("Return task instance primary key part of the key."),
        Some(wrap_pyfunction!(primary, module)?.into_any()),
    )?;
    class.method(
        "with_try_number",
        Binding::Instance,
        parameters![
            self,
            try_number: "int",
        ],
        Some("TaskInstanceKey"),
        Some("Return TaskInstanceKey with provided ``try_number``."),
        Some(wrap_pyfunction!(with_try_number, module)?.into_any()),
    )?;
    class.method(
        "key",
        Binding::Property,
        parameters![self],
        Some("TaskInstanceKey"),
        Some(
            "\n        For API-compatibility with TaskInstance.\n\n        Returns self\n        ",
        ),
        Some(wrap_pyfunction!(key, module)?.into_any()),
    )?;
    class.method(
        "from_dict",
        Binding::Class,
        parameters![cls, dictionary,],
        None,
        Some("Create TaskInstanceKey from dictionary."),
        Some(wrap_pyfunction!(from_dict, module)?.into_any()),
    )?;
    class.register(&named_tuple)?;

    let class = ClassNamespace::new(
        module,
        "DagRunProtocol",
        "Minimal interface for a Dag run available during the execution.",
    )?;
    class.fields(&[
        ("dag_id", "str"),
        ("run_id", "str"),
        ("logical_date", "AwareDatetime | None"),
        ("data_interval_start", "AwareDatetime | None"),
        ("data_interval_end", "AwareDatetime | None"),
        ("run_after", "AwareDatetime"),
        ("start_date", "AwareDatetime | None"),
        ("end_date", "AwareDatetime | None"),
        ("clear_number", "int | None"),
        ("run_type", "DagRunType"),
        ("state", "DagRunState"),
        ("conf", "dict[str, Any] | None"),
        ("triggering_user_name", "str | None"),
        ("consumed_asset_events", "list[AssetEventDagRunReference]"),
        ("partition_key", "str | None"),
        ("partition_date", "AwareDatetime | None"),
        ("note", "str | None"),
    ])?;
    class.register(&protocol)?;

    let class = ClassNamespace::new(
        module,
        "RuntimeTaskInstanceProtocol",
        "Minimal interface for a task instance available during the execution.",
    )?;
    class.fields(&[
        ("id", "uuid.UUID"),
        ("dag_version_id", "uuid.UUID"),
        ("task", "BaseOperator"),
        ("task_id", "str"),
        ("dag_id", "str"),
        ("run_id", "str"),
        ("try_number", "int"),
        ("map_index", "int | None"),
        ("region_id", "uuid.UUID | None"),
        ("region_index", "int | None"),
        ("max_tries", "int"),
        ("hostname", "str | None"),
        ("start_date", "AwareDatetime"),
        ("end_date", "AwareDatetime | None"),
        ("state", "TaskInstanceState | None"),
        ("is_mapped", "bool | None"),
        ("rendered_map_index", "str | None"),
    ])?;
    class.namespace.set_item("hostname", py.None())?;
    class.namespace.set_item("end_date", py.None())?;
    class.namespace.set_item("state", py.None())?;
    class.namespace.set_item("is_mapped", py.None())?;
    class.namespace.set_item("rendered_map_index", py.None())?;
    class.method(
        "log_url",
        Binding::Property,
        parameters![self],
        Some("str"),
        None,
        None,
    )?;
    class.method(
        "mark_success_url",
        Binding::Property,
        parameters![self],
        Some("str"),
        None,
        None,
    )?;
    class.method(
        "stats_tags",
        Binding::Property,
        parameters![self],
        Some("dict[str, str]"),
        None,
        None,
    )?;
    class.method(
        "loop",
        Binding::Property,
        parameters![self],
        Some("LoopContextAccessor | None"),
        None,
        None,
    )?;
    class.method(
        "loop_decision",
        Binding::Property,
        parameters![self],
        Some("LoopDecision | None"),
        None,
        None,
    )?;
    class.method(
        "expanded_ti_count",
        Binding::Property,
        parameters![self],
        Some("int | None"),
        None,
        None,
    )?;
    class.method(
        "xcom_pull",
        Binding::Instance,
        parameters![
            self,
            task_ids: "str | Iterable[str] | None" = Null,
            dag_id: "str | None" = Null,
            key: "str" = XcomReturnKey,
            include_prior_dates: "bool" = False;
            map_indexes: "int | Iterable[int] | None | ArgNotSet" = NotSet,
            default: "Any" = Null,
            run_id: "str | None" = Null,
        ],
        Some("Any"),
        None,
        None,
    )?;
    class.method(
        "xcom_push",
        Binding::Instance,
        parameters![
            self,
            key: "str",
            value: "Any",
        ],
        Some("None"),
        None,
        None,
    )?;
    class.method(
        "get_template_context",
        Binding::Instance,
        parameters![self],
        Some("Context"),
        None,
        None,
    )?;
    class.method(
        "render_templates",
        Binding::Instance,
        parameters![
            self,
            context: "Context | None" = Null,
            jinja_env: "jinja2.Environment | None" = Null,
        ],
        Some("BaseOperator"),
        None,
        None,
    )?;
    class.method(
        "get_first_reschedule_date",
        Binding::Instance,
        parameters![
            self,
            context: "Context",
        ],
        Some("AwareDatetime | None"),
        None,
        None,
    )?;
    class.method(
        "get_previous_dagrun",
        Binding::Instance,
        parameters![
            self,
            state: "str | None" = Null,
        ],
        Some("DagRunProtocol | None"),
        None,
        None,
    )?;
    class.method(
        "update_dagrun_note",
        Binding::Instance,
        parameters![
            self,
            note: "str | None",
        ],
        Some("None"),
        None,
        None,
    )?;
    class.method(
        "get_previous_ti",
        Binding::Instance,
        parameters![
            self,
            state: "TaskInstanceState | None" = Null,
            logical_date: "AwareDatetime | None" = Null,
            map_index: "int" = MinusOne,
        ],
        Some("PreviousTIResponse | None"),
        Some("\n        Return the previous task instance matching the given criteria.\n\n        Inside a loop, this is the task instance at the same iteration in the closest earlier Dag run\n        that reached that iteration, not that run's last iteration.\n        "),
        None,
    )?;
    class.method(
        "get_ti_count",
        Binding::Static,
        parameters![
            dag_id: "str",
            map_index: "int | None" = Null,
            task_ids: "list[str] | None" = Null,
            task_group_id: "str | None" = Null,
            logical_dates: "list[AwareDatetime] | None" = Null,
            run_ids: "list[str] | None" = Null,
            states: "list[str] | None" = Null,
        ],
        Some("int"),
        None,
        None,
    )?;
    class.method(
        "get_task_states",
        Binding::Static,
        parameters![
            dag_id: "str",
            map_index: "int | None" = Null,
            task_ids: "list[str] | None" = Null,
            task_group_id: "str | None" = Null,
            logical_dates: "list[AwareDatetime] | None" = Null,
            run_ids: "list[str] | None" = Null,
        ],
        Some("dict[str, Any]"),
        None,
        None,
    )?;
    class.method(
        "get_dr_count",
        Binding::Static,
        parameters![
            dag_id: "str",
            logical_dates: "list[AwareDatetime] | None" = Null,
            run_ids: "list[str] | None" = Null,
            states: "list[str] | None" = Null,
        ],
        Some("int"),
        None,
        None,
    )?;
    class.method(
        "get_dagrun_state",
        Binding::Static,
        parameters![
            dag_id: "str",
            run_id: "str",
        ],
        Some("str"),
        None,
        None,
    )?;
    class.method(
        "get_dag",
        Binding::Static,
        parameters![dag_id: "str"],
        Some("DagResult"),
        None,
        None,
    )?;
    class.register(&protocol)?;

    let class = ClassNamespace::new(
        module,
        "TaskInstance",
        "\n    Protocol for TaskInstance available during runtime.\n\n    This class provides the interface for interacting with TaskInstance attributes\n    and methods (like xcom_pull/push) within the Task SDK.\n    ",
    )?;
    class.register(&module.getattr("RuntimeTaskInstanceProtocol")?)?;

    let class = ClassNamespace::new(
        module,
        "OutletEventAccessorProtocol",
        "Protocol for managing access to a specific outlet event accessor.",
    )?;
    class.fields(&[
        ("key", "BaseAssetUniqueKey"),
        ("extra", "dict[str, JsonValue]"),
        ("asset_alias_events", "list[AssetAliasEvent]"),
        ("partition_keys", "set[str]"),
    ])?;
    class.method(
        "__init__",
        Binding::Instance,
        parameters![
            self;
            key: "BaseAssetUniqueKey",
            extra: "dict[str, JsonValue]",
            asset_alias_events: "list[AssetAliasEvent]",
            partition_keys: "set[str]" = Ellipsis,
        ],
        Some("None"),
        None,
        None,
    )?;
    class.method(
        "add",
        Binding::Instance,
        parameters![
            self,
            asset: "Asset",
            extra: "dict[str, JsonValue] | None" = Null,
        ],
        Some("None"),
        None,
        None,
    )?;
    class.method(
        "add_partitions",
        Binding::Instance,
        parameters![
            self,
            keys: "str | list[str]",
        ],
        Some("None"),
        None,
        None,
    )?;
    class.register(&protocol)?;

    let class = ClassNamespace::new(
        module,
        "OutletEventAccessorsProtocol",
        "Protocol for managing access to outlet event accessors.",
    )?;
    class.method(
        "__iter__",
        Binding::Instance,
        parameters![self],
        Some("Iterator[Asset | AssetAlias]"),
        None,
        None,
    )?;
    class.method(
        "__len__",
        Binding::Instance,
        parameters![self],
        Some("int"),
        None,
        None,
    )?;
    class.method(
        "__getitem__",
        Binding::Instance,
        parameters![
            self,
            key: "Asset | AssetAlias | AssetRef",
        ],
        Some("OutletEventAccessorProtocol"),
        None,
        None,
    )?;
    class.register(&protocol)?;

    module.setattr(
        "__all__",
        PyList::new(py, ["TaskInstance", "TaskInstanceKey"])?,
    )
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
