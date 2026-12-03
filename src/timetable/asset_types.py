"""Python class definitions for the native SDK asset timetable module."""

from __future__ import annotations

from typing import TYPE_CHECKING

import attrs
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.sdk.definitions.asset import BaseAsset
from airflow.sdk.definitions.partition_mappers.identity import IdentityMapper

if TYPE_CHECKING:
    from airflow.sdk.definitions.partition_mappers.base import PartitionMapper


@attrs.define
class AssetTriggeredTimetable(BaseTimetable):
    """Schedule a Dag when its asset condition is satisfied.

    The `assets` argument supplies the asset expression. The default for
    `batch_asset_events` comes from the scheduler setting. AND conditions
    and partition rollups require batching and enable it by default.
    """

    asset_triggered = True
    asset_condition: BaseAsset = attrs.field(alias="assets")
    batch_asset_events: bool = attrs.field(
        default=attrs.Factory(_default_batch_asset_events, takes_self=True),  # noqa: F821
        kw_only=True,
    )

    def get_batching_requirement(self) -> str | None:
        """Return why this timetable requires batching, if it does."""
        return _asset_batching_requirement(self.asset_condition)  # noqa: F821

    def validate(self) -> None:
        _validate(self)  # noqa: F821


@attrs.define
class PartitionedAssetTimetable(AssetTriggeredTimetable):
    """Schedule a Dag from partitioned asset events."""

    partition_mapper_config: dict[BaseAsset, PartitionMapper] = attrs.field(
        factory=dict
    )
    default_partition_mapper: PartitionMapper = IdentityMapper()

    # The factory needs the partition mappers to be initialized first.
    batch_asset_events: bool = attrs.field(
        default=attrs.Factory(_default_batch_asset_events, takes_self=True),  # noqa: F821
        kw_only=True,
    )

    def get_batching_requirement(self) -> str | None:
        reason = _partition_batching_requirement(self)  # noqa: F821
        return reason or super().get_batching_requirement()


class PartitionedAtRuntime(BaseTimetable):
    """Mark a timetable whose partition keys are determined at runtime."""

    can_be_scheduled = False
    partitioned_at_runtime = True


@attrs.define(kw_only=True)
class AssetOrTimeSchedule(AssetTriggeredTimetable):
    """Schedule a Dag when its asset condition or time schedule is satisfied."""

    asset_condition: BaseAsset = attrs.field(alias="assets", converter=_coerce_assets)  # noqa: F821
    timetable: BaseTimetable

    batch_asset_events: bool = attrs.field(
        default=attrs.Factory(_default_batch_asset_events, takes_self=True),  # noqa: F821
        kw_only=True,
    )

    def __attrs_post_init__(self) -> None:
        _copy_schedule_limits(self)  # noqa: F821


@attrs.define(kw_only=True)
class AssetAndTimeSchedule(BaseTimetable):
    """Gate a time-based schedule on an asset condition."""

    asset_gated = True
    asset_condition: BaseAsset = attrs.field(alias="assets", converter=_coerce_assets)  # noqa: F821
    timetable: BaseTimetable

    @property
    def active_runs_limit(self) -> int | None:
        return self.timetable.active_runs_limit

    @property
    def can_be_scheduled(self) -> bool:
        return self.timetable.can_be_scheduled
