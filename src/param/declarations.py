# Native helpers are installed by the PyO3 module loader.
# ruff: noqa: F821, F822
from collections.abc import ItemsView, MutableMapping, ValuesView
from copy import deepcopy

from airflow.sdk.definitions._internal.mixins import ResolveMixin
from airflow.sdk.definitions._internal.types import NOTSET

__all__ = ["DagParam", "Param", "ParamsDict", "process_params"]


class Param:
    """A default value and its JSON Schema validation rules."""

    __version__ = 1
    CLASS_IDENTIFIER = "__class"

    def __init__(self, default=NOTSET, description=None, source=None, **kwargs):
        _init_param(self, default, description, source, kwargs)

    def __copy__(self):
        return Param(
            self.value, self.description, source=self.source, schema=self.schema
        )

    _check_json = staticmethod(_check_json)

    def resolve(self, value=NOTSET, suppress_exception=False):
        return _resolve_param(self, value, suppress_exception)

    def dump(self):
        return _dump_param(self)

    @property
    def has_value(self):
        return self.value is not NOTSET and self.value is not None

    def serialize(self):
        return _serialize_param(self)

    @staticmethod
    def deserialize(data, version):
        return _deserialize_param(data, version)


class ParamsDict(MutableMapping[str, object]):
    """A mutable mapping that stores Params and resolves values on lookup."""

    __version__ = 1
    __slots__ = ["__dict", "suppress_exception"]

    def __init__(self, dict_obj=None, suppress_exception=False):
        self.__dict = _wrap_params(dict_obj)
        self.suppress_exception = suppress_exception

    def __eq__(self, other):
        if isinstance(other, ParamsDict):
            other = other.dump()
        if isinstance(other, dict):
            return self.dump() == other
        return NotImplemented

    def __hash__(self):
        return hash(self.dump())

    def __copy__(self):
        return ParamsDict(self.__dict, self.suppress_exception)

    def __deepcopy__(self, memo):
        return ParamsDict(deepcopy(self.__dict, memo), self.suppress_exception)

    def __contains__(self, key):
        return key in self.__dict

    def __len__(self):
        return len(self.__dict)

    def __delitem__(self, key):
        del self.__dict[key]

    def __iter__(self):
        return iter(self.__dict)

    def __repr__(self):
        return repr(self.dump())

    def __setitem__(self, key, value):
        _set_param(self.__dict, self.suppress_exception, key, value)

    def __getitem__(self, key):
        return self.get_param(key).resolve(suppress_exception=self.suppress_exception)

    def get_param(self, key):
        return self.__dict[key]

    def items(self):
        return ItemsView(self.__dict)

    def values(self):
        return ValuesView(self.__dict)

    def update(self, *args, **kwargs):
        if len(args) == 1 and not kwargs and isinstance(args[0], ParamsDict):
            return super().update(args[0].__dict)
        return super().update(*args, **kwargs)

    def dump(self):
        return _collect_params(self, True, False)

    def validate(self):
        return _collect_params(self, self.suppress_exception, True)

    def serialize(self):
        return self.dump()

    @staticmethod
    def deserialize(data, version):
        return _deserialize_mapping(data, version)

    def _fill_missing_param_source(self, source=None):
        _fill_sources(self.__dict, source)

    @staticmethod
    def filter_params_by_source(params, source):
        return _filter_sources(params.__dict, source)


class DagParam(ResolveMixin):
    """A reference to a parameter in a DAG run's context."""

    def __init__(self, current_dag, name, default=NOTSET):
        _init_dag_param(self, current_dag, name, default)

    def iter_references(self):
        return ()

    def resolve(self, context):
        return _resolve_dag_param(self, context)

    def serialize(self):
        return _serialize_dag_param(self)

    @classmethod
    def deserialize(cls, data, dags):
        return _deserialize_dag_param(cls, data, dags)
