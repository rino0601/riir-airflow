from __future__ import annotations

import importlib
import importlib.machinery
import importlib.util
import pkgutil
import sys
from collections.abc import Mapping
from types import ModuleType

from riir_airflow import _lowlevel

_active = False


def activate(replacements: Mapping[str, ModuleType] | None = None) -> None:
    global _active
    if _active:
        return
    if replacements is None:
        modules, ready = _lowlevel.airflow_module_replacements()
    else:
        modules, ready = replacements, []
    loader = _ReplacementLoader(modules)
    sys.meta_path.insert(0, loader)
    try:
        loader.register(ready)
        for name in ready:
            loader.exec_module(modules[name])
        if "airflow" not in modules:
            # Finish the SDK before the stock root imports settings and plugins.
            for package in reversed(loader.parents):
                package.__spec__.loader.exec_module(package)
            for name in sorted(
                modules.keys() - set(ready), key=lambda n: (n.count("."), n)
            ):
                _install(name, modules[name], loader)
    except BaseException:
        sys.meta_path.remove(loader)
        for module in reversed(loader.linked):
            name = module.__name__
            if sys.modules.get(name) is module:
                del sys.modules[name]
            parent_name, _, child = name.rpartition(".")
            parent = modules.get(parent_name, sys.modules.get(parent_name))
            if parent is not None and vars(parent).get(child) is module:
                delattr(parent, child)
        raise
    if "airflow" not in modules:
        sys.meta_path.remove(loader)
    _active = True


class _ReplacementLoader:
    def __init__(self, modules: Mapping[str, ModuleType]) -> None:
        self.modules = modules
        self.linked = []
        self.parents = []
        self.packages = set()
        if "airflow" in modules:
            for name in modules:
                while "." in name:
                    name = name.rpartition(".")[0]
                    self.packages.add(name)

    def register(self, ready: list[str]) -> None:
        def link(name):
            # A ready child may belong to a package with unported imports.
            # Link it without publishing the uninitialized package.
            if name in self.modules and name not in ready:
                return self.modules[name]
            original = sys.modules.get(name)
            if original is not None:
                if name not in self.modules or original is self.modules[name]:
                    return original
                _invalidate_caches(name, original)
            parent_name, _, child = name.rpartition(".")
            parent = link(parent_name) if parent_name else None
            path = getattr(parent, "__path__", []) if parent is not None else None
            spec = self.find_spec(name, path)
            if spec is None:
                spec = importlib.machinery.PathFinder.find_spec(name, path)
                if spec is None:
                    raise ModuleNotFoundError(f"No module named {name!r}", name=name)
                if spec.submodule_search_locations is None:
                    # A file shadowing a package must report its own import error.
                    spec.loader.exec_module(importlib.util.module_from_spec(spec))
                    raise ModuleNotFoundError(f"{name!r} is not a package", name=name)
            module = importlib.util.module_from_spec(spec)
            sys.modules[name] = module
            self.linked.append(module)
            if parent is not None:
                setattr(parent, child, module)
            if spec.loader is not self:
                self.parents.append(module)
            return module

        for name in ready:
            link(name)

    def find_spec(self, fullname, path=None, target=None):
        if fullname in self.packages:
            spec = importlib.util.spec_from_loader(fullname, self, is_package=True)
            spec.submodule_search_locations = pkgutil.extend_path([], fullname)
            return spec
        if fullname in self.modules:
            if "__path__" in vars(self.modules[fullname]):
                return importlib.util.spec_from_loader(fullname, self, is_package=True)
            spec = importlib.util.spec_from_loader(fullname, self)
            # Retain the package's child imports without executing its initializer.
            upstream = importlib.machinery.PathFinder.find_spec(fullname, path)
            if upstream is not None:
                spec.submodule_search_locations = upstream.submodule_search_locations
            return spec
        return None

    def create_module(self, spec):
        return self.modules.get(spec.name)

    def exec_module(self, module):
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
    # The parent may have imported this child and then exported a callable
    # under the same name. Preserve the completed package initialization.
    if original is module and module.__loader__ is loader:
        return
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
