# Runtime type references are forward annotations and native helpers are
# injected by the PyO3 module before these classes are defined.
# ruff: noqa: F821

from __future__ import annotations

import datetime
from typing import Any, NamedTuple, NotRequired, Protocol, TypedDict, runtime_checkable

from airflow.serialization.definitions.assets import SerializedAssetBase


class PartitionMapperInfo(TypedDict):
    """JSON-serializable snapshot of an asset's partition mapper."""

    is_rollup: bool
    name: NotRequired[str]
    uri: NotRequired[str]


class DataInterval(NamedTuple):
    """The timezone-aware start and end of a run's data interval."""

    start: DateTime
    end: DateTime

    @classmethod
    def exact(cls, at: DateTime) -> DataInterval:
        return cls(start=at, end=at)


class TimeRestriction(NamedTuple):
    """Inclusive earliest and latest scheduling bounds, with a catchup policy."""

    earliest: DateTime | None
    latest: DateTime | None
    catchup: bool


class DagRunInfo(NamedTuple):
    """The time, data interval, and optional partition of a scheduled run."""

    run_after: DateTime
    data_interval: DataInterval | None
    partition_date: DateTime | None = None
    partition_key: str | None = None

    @classmethod
    def exact(cls, at: DateTime) -> DagRunInfo:
        return _dag_run_exact(cls, at)

    @classmethod
    def interval(cls, start: DateTime, end: DateTime) -> DagRunInfo:
        return _dag_run_interval(cls, start, end)

    @property
    def logical_date(self: DagRunInfo) -> DateTime | None:
        return _logical_date(self)


class _NullAsset(SerializedAssetBase):
    def __bool__(self) -> bool:
        return False

    def as_expression(self) -> Any:
        return None

    def iter_assets(self) -> Iterator[tuple[SerializedAssetUniqueKey, SerializedAsset]]:
        return iter(())

    def iter_asset_aliases(self) -> Iterator[tuple[str, SerializedAssetAlias]]:
        return iter(())

    def iter_asset_refs(self) -> Iterator[SerializedAssetRef]:
        return iter(())

    def iter_dag_dependencies(self, source, target) -> Iterator[DagDependency]:
        return iter(())


@runtime_checkable
class Timetable(Protocol):
    """Protocol for Core timetables that schedule Dag runs."""

    description: str = ""
    periodic: bool = True
    can_be_scheduled: bool = _defaults["can_be_scheduled"]
    run_ordering: Sequence[str] = ("data_interval_end", "logical_date")
    active_runs_limit: int | None = _defaults["active_runs_limit"]
    asset_condition: SerializedAssetBase = _NullAsset()
    batch_asset_events: bool = False
    partitioned: bool = False
    asset_triggered: bool = _defaults["asset_triggered"]
    asset_gated: bool = _defaults["asset_gated"]
    partitioned_at_runtime: bool = _defaults["partitioned_at_runtime"]

    def group_asset_events(
        self, events: Sequence[AssetEvent], triggered_date: DateTime
    ) -> Iterable[tuple[DateTime, Sequence[AssetEvent]]]:
        yield from _group_asset_events(self, events, triggered_date)

    def get_partition_mapper(self, *, name: str = "", uri: str = "") -> PartitionMapper:
        return _get_partition_mapper(self, name, uri)

    def iter_partition_dagrun_infos(
        self, *, earliest: datetime.datetime, latest: datetime.datetime
    ) -> Iterable[DagRunInfo]:
        return _iter_partition_dagrun_infos(self)

    def localize_partition_datetime(self, dt: datetime.datetime) -> DateTime:
        return _coerce_datetime(dt)

    def resolve_partition_date(
        self, partition_key: str | None
    ) -> datetime.datetime | None:
        return _resolve_partition_date(self, partition_key)

    def _decode_partition_date(self, partition_key: str) -> datetime.datetime | None:
        return None

    @property
    def partition_mapper_info(self) -> list[PartitionMapperInfo]:
        return []

    @classmethod
    def deserialize(cls, data: dict[str, Any]) -> Timetable:
        return cls()

    def serialize(self) -> dict[str, Any]:
        return {}

    def validate(self) -> None:
        return _validate(self)

    @property
    def summary(self) -> str:
        return type(self).__name__

    @property
    def type_name(self) -> str:
        return _type_name(self)

    def infer_manual_data_interval(self, *, run_after: DateTime) -> DataInterval:
        raise NotImplementedError()

    def next_dagrun_info(
        self,
        *,
        last_automated_data_interval: DataInterval | None,
        restriction: TimeRestriction,
    ) -> DagRunInfo | None:
        raise NotImplementedError()

    def generate_run_id(
        self,
        *,
        run_type: DagRunType,
        run_after: DateTime,
        data_interval: DataInterval | None,
        **extra,
    ) -> str:
        return _generate_run_id(run_type, run_after)

    def next_dagrun_info_v2(
        self, *, last_dagrun_info: DagRunInfo | None, restriction: TimeRestriction
    ) -> DagRunInfo | None:
        return _next_dagrun_info_v2(self, last_dagrun_info, restriction)

    def next_run_info_from_dag_model(self, *, dag_model: DagModel) -> DagRunInfo | None:
        return _next_run_info_from_dag_model(self, dag_model)

    def run_info_from_dag_run(self, *, dag_run: DagRun) -> DagRunInfo:
        return _run_info_from_dag_run(self, dag_run)
