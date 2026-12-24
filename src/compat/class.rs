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

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyTuple};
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
