# Native helpers are installed in this namespace by the PyO3 module loader.
# ruff: noqa: F821
from __future__ import annotations

import logging

from upath.extensions import ProxyUPath, classmethod_or_method

log = logging.getLogger(__name__)


class _TrackingFileWrapper:
    """Wrapper that tracks file operations to intercept lineage."""

    def __init__(self, path, obj):
        super().__init__()
        self._path = path
        self._obj = obj

    def __getattr__(self, name):
        from airflow.sdk.lineage import get_hook_lineage_collector

        if not callable(attr := getattr(self._obj, name)):
            return attr

        def wrapper(*args, **kwargs):
            if name == "read":
                get_hook_lineage_collector().add_input_asset(
                    context=self._path, uri=str(self._path)
                )
            elif name == "write":
                get_hook_lineage_collector().add_output_asset(
                    context=self._path, uri=str(self._path)
                )
            return attr(*args, **kwargs)

        return wrapper

    def __iter__(self):
        return iter(self._obj)

    def __getitem__(self, key):
        return self._obj[key]

    def __enter__(self):
        self._obj.__enter__()
        return self

    def __exit__(self, exc_type, exc_val, exc_tb):
        self._obj.__exit__(exc_type, exc_val, exc_tb)


class ObjectStoragePath(ProxyUPath):
    """A path-like object for object storage."""

    __version__ = 1

    sep = "/"
    root_marker = "/"

    __slots__ = ("_conn_id", "_hash_cached")

    def __init__(self, *args, protocol=None, conn_id=None, **storage_options):
        _initialize(self, args, protocol, conn_id, storage_options)

    @classmethod_or_method
    def _from_upath(cls_or_self, upath, /):
        return _from_upath(cls_or_self, upath)

    def _inject_authenticated_fs(self, wrapped):
        _inject_authenticated_fs(self, wrapped)

    @property
    def conn_id(self):
        return _conn_id(self)

    @property
    def fs(self):
        return _fs(self)

    @property
    def container(self):
        return _bucket(self)

    @property
    def bucket(self):
        return _bucket(self)

    @property
    def key(self):
        return _key(self)

    @property
    def namespace(self):
        return _namespace(self)

    def open(self, mode="r", **kwargs):
        return _open(self, mode, kwargs)

    def stat(self):
        return _stat(self)

    def samefile(self, other_path):
        return _samefile(self, other_path)

    def replace(self, target):
        return _replace(self, target)

    @classmethod
    def cwd(cls):
        return _cwd(cls)

    @classmethod
    def home(cls):
        return _home(cls)

    def ukey(self):
        return _ukey(self)

    def checksum(self):
        return _checksum(self)

    def read_block(self, offset, length, delimiter=None):
        return _read_block(self, offset, length, delimiter)

    def sign(self, expiration=100, **kwargs):
        return _sign(self, expiration, kwargs)

    def size(self):
        return _size(self)

    def _cp_file(self, dst, **kwargs):
        return _cp_file(self, dst, kwargs)

    def copy(self, dst, recursive=False, **kwargs):
        return _copy(self, dst, recursive, kwargs)

    def copy_into(self, target_dir, recursive=False, **kwargs):
        return _copy_into(self, target_dir, recursive, kwargs)

    def move(self, path, recursive=False, **kwargs):
        return _move(self, path, recursive, kwargs)

    def move_into(self, target_dir, recursive=False, **kwargs):
        return _move_into(self, target_dir, recursive, kwargs)

    def serialize(self):
        return _serialize(self)

    @classmethod
    def deserialize(cls, data, version):
        return _deserialize(cls, data, version)

    def samestore(self, other):
        return _samestore(self, other)

    def __hash__(self):
        return _hash(self)

    def __eq__(self, other):
        return _eq(self, other)

    def __str__(self):
        return _str(self)
