"""Python class definitions for the native SDK trigger timetable module."""

from __future__ import annotations

import datetime
from typing import TYPE_CHECKING

import attrs
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.sdk.definitions.timetables._cron import CronMixin
from airflow.sdk.definitions.timetables._delta import DeltaMixin

if TYPE_CHECKING:
    from dateutil.relativedelta import relativedelta
    from pendulum.tz.timezone import FixedTimezone, Timezone


@attrs.define
class DeltaTriggerTimetable(DeltaMixin, BaseTimetable):
    """Trigger runs at a fixed delta, with an independent data interval."""

    interval: datetime.timedelta | relativedelta = attrs.field(
        kw_only=True, default=datetime.timedelta()
    )


@attrs.define
class CronTriggerTimetable(CronMixin, BaseTimetable):
    """Trigger runs on a cron schedule, with an independent data interval.

    Without a start time or prior runs, run_immediately selects the first run.
    False waits for the next cron time and True uses the most recent cron time.
    A timedelta allows the most recent cron time within that lookback window.
    None uses 10 percent of the time between adjacent cron times.
    """

    interval: datetime.timedelta | relativedelta = attrs.field(
        kw_only=True, default=datetime.timedelta()
    )
    run_immediately: bool | datetime.timedelta = attrs.field(
        kw_only=True, default=False
    )


@attrs.define(init=False)
class MultipleCronTriggerTimetable(BaseTimetable):
    """Trigger at most one run at each time selected by any of the crons."""

    timetables: list[CronTriggerTimetable]

    def __init__(
        self,
        *crons: str,
        timezone: str | Timezone | FixedTimezone,
        interval: datetime.timedelta | relativedelta = datetime.timedelta(),
        run_immediately: bool | datetime.timedelta = False,
    ) -> None:
        self.__attrs_init__(
            _cron_timetables(  # noqa: F821
                CronTriggerTimetable, crons, timezone, interval, run_immediately
            ),
        )


@attrs.define
class CronPartitionTimetable(CronTriggerTimetable):
    """Trigger runs for partition keys derived from a cron schedule.

    A positive run_offset moves the partition date ahead by that many cron
    intervals. A negative offset moves it back. key_format formats that date.
    """

    run_offset: int | datetime.timedelta | relativedelta | None = None
    key_format: str = "%Y-%m-%dT%H:%M:%S"

    def __init__(
        self,
        cron: str,
        *,
        timezone: str | Timezone | FixedTimezone,
        run_offset: int | datetime.timedelta | relativedelta | None = None,
        run_immediately: bool | datetime.timedelta = False,
        key_format: str = "%Y-%m-%dT%H:%M:%S",
    ) -> None:
        _validate_run_offset(run_offset)  # noqa: F821
        self.__attrs_init__(
            cron,
            timezone=timezone,
            run_offset=run_offset,
            run_immediately=run_immediately,
            key_format=key_format,
        )
