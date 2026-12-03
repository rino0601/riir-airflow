# Native helpers are installed in this namespace by the PyO3 module loader.
# ruff: noqa: F821
from __future__ import annotations

from functools import cache as _cache
from typing import TYPE_CHECKING, Any

import attr as _attr
from airflow.sdk.configuration import conf as _conf
from airflow.sdk.definitions._internal.logging_mixin import (
    LoggingMixin as _LoggingMixin,
)

if TYPE_CHECKING:
    from airflow.sdk import BaseHook, ObjectStoragePath
    from airflow.sdk.definitions.asset import Asset
    from pydantic.types import JsonValue

    type LineageContext = BaseHook | ObjectStoragePath

__all__ = [
    "AssetLineageInfo",
    "ExtraLineageInfo",
    "HookLineage",
    "HookLineageCollector",
    "HookLineageReader",
    "MAX_COLLECTED_ASSETS",
    "MAX_COLLECTED_EXTRA",
    "NoOpCollector",
    "get_hook_lineage_collector",
]

MAX_COLLECTED_ASSETS = _conf.getint("lineage", "max_assets_per_collector", fallback=100)
MAX_COLLECTED_EXTRA = _conf.getint("lineage", "max_extras_per_collector", fallback=200)


@_attr.define
class AssetLineageInfo:
    """An asset, its occurrence count, and the context that reported it."""

    asset: Asset
    count: int
    context: LineageContext


@_attr.define
class ExtraLineageInfo:
    """A metadata entry, its occurrence count, and the context that reported it."""

    key: str
    value: Any
    count: int
    context: LineageContext


@_attr.define
class HookLineage:
    """A snapshot of collected inputs, outputs, and additional metadata."""

    inputs: list[AssetLineageInfo] = _attr.field(factory=list)
    outputs: list[AssetLineageInfo] = _attr.field(factory=list)
    extra: list[ExtraLineageInfo] = _attr.field(factory=list)


def _call_factory(factory, kwargs, extra):
    return factory(**kwargs, extra=extra)


class HookLineageCollector(_LoggingMixin):
    """Collect asset and metadata lineage from hooks."""

    def __init__(self, **kwargs):
        super().__init__(**kwargs)
        _initialize(self)

    def create_asset(
        self,
        *,
        scheme: str | None = None,
        uri: str | None = None,
        name: str | None = None,
        group: str | None = None,
        asset_kwargs: dict | None = None,
        asset_extra: dict[str, JsonValue] | None = None,
    ) -> Asset | None:
        """Create an asset by URI or name, or use the provider factory for a scheme."""
        return _create_asset(self, scheme, uri, name, group, asset_kwargs, asset_extra)

    def add_input_asset(
        self,
        context: LineageContext,
        scheme: str | None = None,
        uri: str | None = None,
        name: str | None = None,
        group: str | None = None,
        asset_kwargs: dict | None = None,
        asset_extra: dict[str, JsonValue] | None = None,
    ):
        """Record an input asset in the supplied context."""
        _add_asset(
            self,
            True,
            context,
            dict(
                scheme=scheme,
                uri=uri,
                name=name,
                group=group,
                asset_kwargs=asset_kwargs,
                asset_extra=asset_extra,
            ),
        )

    def add_output_asset(
        self,
        context: LineageContext,
        scheme: str | None = None,
        uri: str | None = None,
        name: str | None = None,
        group: str | None = None,
        asset_kwargs: dict | None = None,
        asset_extra: dict[str, JsonValue] | None = None,
    ):
        """Record an output asset in the supplied context."""
        _add_asset(
            self,
            False,
            context,
            dict(
                scheme=scheme,
                uri=uri,
                name=name,
                group=group,
                asset_kwargs=asset_kwargs,
                asset_extra=asset_extra,
            ),
        )

    def add_extra(self, context: LineageContext, key: str, value: Any):
        """Record additional metadata in the supplied context."""
        _add_extra(self, context, key, value)

    @property
    def collected_assets(self) -> HookLineage:
        """Return a snapshot of the current lineage."""
        return _snapshot(self)

    @property
    def has_collected(self) -> bool:
        """Return whether any lineage has been recorded."""
        return _has_collected(self)


class NoOpCollector(HookLineageCollector):
    """Discard lineage when no reader is registered."""

    def add_input_asset(self, *_, **__):
        pass

    def add_output_asset(self, *_, **__):
        pass

    def add_extra(self, *_, **__):
        pass

    @property
    def collected_assets(self) -> HookLineage:
        return _disabled_snapshot(self)


class HookLineageReader(_LoggingMixin):
    """Read lineage from the shared hook collector."""

    def __init__(self, **kwargs):
        super().__init__(**kwargs)
        self.lineage_collector = get_hook_lineage_collector()

    def retrieve_hook_lineage(self) -> HookLineage:
        """Return the current lineage snapshot."""
        return self.lineage_collector.collected_assets


get_hook_lineage_collector = _cache(_select_collector)
