# Licensed to the Apache Software Foundation (ASF) under one
# or more contributor license agreements.  See the NOTICE file
# distributed with this work for additional information
# regarding copyright ownership.  The ASF licenses this file
# to you under the Apache License, Version 2.0 (the
# "License"); you may not use this file except in compliance
# with the License.  You may obtain a copy of the License at
#
#   http://www.apache.org/licenses/LICENSE-2.0
#
# Unless required by applicable law or agreed to in writing,
# software distributed under the License is distributed on an
# "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY
# KIND, either express or implied.  See the License for the
# specific language governing permissions and limitations
# under the License.

# Native callbacks are supplied by the PyO3 module initializer.
# ruff: noqa: F821
from __future__ import annotations

import operator
import os
from collections.abc import Collection
from typing import TYPE_CHECKING, Any, ClassVar, Self, overload

import attrs
from airflow.sdk.configuration import conf
from airflow.sdk.definitions.asset.access_control import AssetAccessControl

if TYPE_CHECKING:
    from airflow.sdk.api.datamodels._generated import AssetProfile
    from airflow.sdk.io.path import ObjectStoragePath
    from airflow.triggers.base import BaseEventTrigger
    from pydantic.types import JsonValue


__all__ = [
    "Asset",
    "AssetAccessControl",
    "Dataset",
    "Model",
    "AssetAlias",
    "AssetAll",
    "AssetAny",
    "AssetNameRef",
    "AssetRef",
    "AssetUriRef",
    "AssetWatcher",
]

SQL_ALCHEMY_CONN = conf.get("database", "SQL_ALCHEMY_CONN", fallback="NOT AVAILABLE")


@attrs.define(frozen=True)
class AssetUniqueKey:
    """
    Columns to identify an unique asset.

    :meta private:
    """

    name: str
    uri: str

    @classmethod
    def from_asset(cls, asset: Asset) -> Self:
        return cls(name=asset.name, uri=asset.uri)

    def to_asset(self) -> Asset:
        return Asset(name=self.name, uri=self.uri)

    @staticmethod
    def from_profile(profile: AssetProfile) -> AssetUniqueKey:
        return _profile_key(profile)


@attrs.define(frozen=True)
class AssetAliasUniqueKey:
    """
    Columns to identify an unique asset alias.

    :meta private:
    """

    name: str

    @classmethod
    def from_asset_alias(cls, asset_alias: AssetAlias) -> Self:
        return cls(name=asset_alias.name)

    def to_asset_alias(self) -> AssetAlias:
        return AssetAlias(name=self.name)


BaseAssetUniqueKey = AssetUniqueKey | AssetAliasUniqueKey


class BaseAsset:
    """
    Protocol for all asset triggers to use in ``DAG(schedule=...)``.

    :meta private:
    """

    @property
    def requires_batching(self) -> bool:
        """Whether this condition needs multiple asset events to be satisfied."""
        return False

    def __or__(self, other: BaseAsset) -> BaseAsset:
        return _combine(self, other, "AssetAny", False)

    def __and__(self, other: BaseAsset) -> BaseAsset:
        return _combine(self, other, "AssetAll", False)


@attrs.define
class AssetWatcher:
    """A representation of an asset watcher. The name uniquely identifies the watch."""

    name: str
    trigger: BaseEventTrigger = attrs.field(validator=_watcher_trigger)


@attrs.define(init=False, unsafe_hash=False)
class Asset(os.PathLike, BaseAsset):
    """A representation of data asset dependencies between workflows."""

    name: str = attrs.field(
        validator=[_asset_name],
    )
    uri: str = attrs.field(
        validator=[_nonempty_identifier],
        converter=_sanitize_uri,
    )
    group: str = attrs.field(
        default=attrs.Factory(operator.attrgetter("asset_type"), takes_self=True),
        validator=[_identifier],
    )
    extra: dict[str, JsonValue] = attrs.field(
        factory=dict,
        converter=_extra_default,
    )
    watchers: list[AssetWatcher] = attrs.field(
        factory=list,
    )
    access_control: AssetAccessControl = attrs.field(
        factory=AssetAccessControl,
    )

    asset_type: ClassVar[str] = "asset"
    __version__: ClassVar[int] = 1

    @overload
    def __init__(
        self,
        name: str,
        uri: str | ObjectStoragePath,
        *,
        group: str = ...,
        extra: dict[str, JsonValue] | None = None,
        watchers: list[AssetWatcher] = ...,
        access_control: AssetAccessControl = ...,
    ) -> None:
        """Canonical; both name and uri are provided."""

    @overload
    def __init__(
        self,
        name: str,
        *,
        group: str = ...,
        extra: dict[str, JsonValue] | None = None,
        watchers: list[AssetWatcher] = ...,
        access_control: AssetAccessControl = ...,
    ) -> None:
        """It's possible to only provide the name, either by keyword or as the only positional argument."""

    @overload
    def __init__(
        self,
        *,
        uri: str | ObjectStoragePath,
        group: str = ...,
        extra: dict[str, JsonValue] | None = None,
        watchers: list[AssetWatcher] = ...,
        access_control: AssetAccessControl = ...,
    ) -> None:
        """It's possible to only provide the URI as a keyword argument."""

    def __init__(
        self,
        name: str | None = None,
        uri: str | ObjectStoragePath | None = None,
        *,
        group: str | None = None,
        extra: dict[str, JsonValue] | None = None,
        watchers: list[AssetWatcher] | None = None,
        access_control: AssetAccessControl | None = None,
    ) -> None:
        _initialize(
            self,
            name,
            uri,
            {
                "group": group,
                "extra": extra,
                "watchers": watchers,
                "access_control": access_control,
            },
        )

    @overload
    @staticmethod
    def ref(*, name: str) -> AssetNameRef: ...

    @overload
    @staticmethod
    def ref(*, uri: str) -> AssetUriRef: ...

    @staticmethod
    def ref(*, name: str = "", uri: str = "") -> AssetRef:
        return _reference(name, uri)

    def __fspath__(self) -> str:
        return self.uri

    def __eq__(self, other: Any) -> bool:
        return _asset_eq(self, other)

    def __hash__(self):
        return _asset_hash(self)

    @property
    def normalized_uri(self) -> str | None:
        """Return the provider-normalized URI when available."""
        return _normalized_uri(self.uri)


class AssetRef(BaseAsset):
    """
    Reference to an asset.

    This class is not intended to be instantiated directly. Call ``Asset.ref``
    instead to create one of the subclasses.

    :meta private:
    """


@attrs.define(hash=True)
class AssetNameRef(AssetRef):
    """Name reference to an asset."""

    name: str


@attrs.define(hash=True)
class AssetUriRef(AssetRef):
    """URI reference to an asset."""

    uri: str


class Dataset(Asset):
    """A representation of dataset dependencies between workflows."""

    asset_type: ClassVar[str] = "dataset"


class Model(Asset):
    """A representation of model dependencies between workflows."""

    asset_type: ClassVar[str] = "model"


@attrs.define(hash=True)
class AssetAlias(BaseAsset):
    """
    A representation of an asset alias.

    An asset alias can be used to create assets at task execution time.
    """

    name: str = attrs.field(validator=_nonempty_identifier)
    group: str = attrs.field(kw_only=True, default="asset", validator=_identifier)


class AssetBooleanCondition(BaseAsset):
    """
    Base class for asset boolean logic.

    :meta private:
    """

    objects: Collection[BaseAsset]

    def __init__(self, *objects: BaseAsset) -> None:
        _condition_init(self, objects)

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, type(self)):
            return NotImplemented
        return self.objects == other.objects

    def __hash__(self) -> int:
        return hash(tuple(self.objects))

    @property
    def requires_batching(self) -> bool:
        return _requires_batching(self.objects, False)


class AssetAny(AssetBooleanCondition):
    """Use to combine assets schedule references in an "or" relationship."""

    def __or__(self, other: BaseAsset) -> BaseAsset:
        return _combine(self, other, "AssetAny", True)

    def __repr__(self) -> str:
        return f"AssetAny({', '.join(map(str, self.objects))})"


class AssetAll(AssetBooleanCondition):
    """Use to combine assets schedule references in an "and" relationship."""

    agg_func = all  # type: ignore[assignment]

    @property
    def requires_batching(self) -> bool:
        return _requires_batching(self.objects, True)

    def __and__(self, other: BaseAsset) -> BaseAsset:
        return _combine(self, other, "AssetAll", True)

    def __repr__(self) -> str:
        return f"AssetAll({', '.join(map(str, self.objects))})"


@attrs.define
class AssetAliasEvent(attrs.AttrsInstance):
    """Representation of asset event to be triggered by an asset alias."""

    source_alias_name: str
    dest_asset_key: AssetUniqueKey
    dest_asset_extra: dict[str, JsonValue]
    extra: dict[str, JsonValue]
