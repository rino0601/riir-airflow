from __future__ import annotations

import importlib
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
    for path in sorted(modules, key=lambda name: (name.count("."), name)):
        _install(path, modules[path])
    _active = True


def _install(path: str, module: ModuleType) -> None:
    parent_name, _, name = path.rpartition(".")
    if not parent_name or not name:
        raise ValueError(f"not a nested Airflow module path: {path}")
    parent = importlib.import_module(parent_name)
    original = sys.modules.get(path)
    _invalidate_caches(path, original)
    sys.modules[path] = module
    setattr(parent, name, module)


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
