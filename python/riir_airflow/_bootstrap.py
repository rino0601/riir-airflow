from __future__ import annotations

import importlib
import importlib.machinery
import importlib.util
import sys
from collections.abc import Mapping
from types import ModuleType

from riir_airflow import _lowlevel

_active = False


def activate(replacements: Mapping[str, ModuleType] | None = None) -> None:
    global _active
    if _active:
        return
    modules = (
        _lowlevel.airflow_module_replacements()
        if replacements is None
        else replacements
    )
    # Airflow can load plugins from its package initializer. Make the
    # replacements available to those imports before importing any parent.
    loader = _ReplacementLoader(modules)
    sys.meta_path.insert(0, loader)
    try:
        for path in sorted(modules, key=lambda name: (name.count("."), name)):
            _install(path, modules[path], loader)
    finally:
        sys.meta_path.remove(loader)
    _active = True


class _ReplacementLoader:
    def __init__(self, modules: Mapping[str, ModuleType]) -> None:
        self.modules = modules

    def find_spec(self, fullname, path=None, target=None):
        if fullname in self.modules:
            spec = importlib.util.spec_from_loader(fullname, self)
            # Retain the package's child imports without executing its initializer.
            upstream = importlib.machinery.PathFinder.find_spec(fullname, path)
            if upstream is not None:
                spec.submodule_search_locations = upstream.submodule_search_locations
            return spec
        return None

    def create_module(self, spec):
        return self.modules[spec.name]

    def exec_module(self, module):
        # Load upstream base classes with the replacement finder already active.
        initialize = vars(module).get("_riir_exec_module")
        if initialize is not None:
            initialize(module)
            del module._riir_exec_module


def _install(path: str, module: ModuleType, loader: _ReplacementLoader) -> None:
    parent_name, _, name = path.rpartition(".")
    if not parent_name or not name:
        raise ValueError(f"not a nested Airflow module path: {path}")
    parent = importlib.import_module(parent_name)
    original = sys.modules.get(path)
    if original is None and "_riir_exec_module" in vars(module):
        importlib.import_module(path)
        return
    if original is not module:
        _invalidate_caches(path, original)
    sys.modules[path] = module
    setattr(parent, name, module)
    loader.exec_module(module)


def _invalidate_caches(path: str, original: ModuleType | None) -> None:
    if original is not None:
        parts = path.split(".")
        for depth in range(1, len(parts)):
            ancestor = sys.modules.get(".".join(parts[:depth]))
            if isinstance(ancestor, ModuleType):
                for name, value in tuple(vars(ancestor).items()):
                    if value is original:
                        vars(ancestor).pop(name, None)
    for module in tuple(sys.modules.values()):
        if not isinstance(module, ModuleType):
            continue
        namespace = vars(module)
        lazy = namespace.get("__lazy_imports")
        if not isinstance(lazy, dict):
            continue
        for name, target in tuple(lazy.items()):
            if isinstance(target, str) and _resolve(module.__name__, target) == path:
                namespace.pop(name, None)


def _resolve(package: str, target: str) -> str | None:
    try:
        return importlib.util.resolve_name(target, package)
    except ImportError:
        return None
