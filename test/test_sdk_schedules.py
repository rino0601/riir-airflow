import subprocess
from textwrap import dedent

import pytest


@pytest.mark.parametrize("interval", ["true", "false"])
def test_schedule_validation(compat_runtime, interval):
    python, _, env = compat_runtime
    subprocess.run(
        [
            python,
            "-c",
            dedent("""
            from datetime import timedelta
            from dateutil.relativedelta import relativedelta
            from riir_airflow._bootstrap import activate

            activate()
            from airflow.sdk import DAG, CronTriggerTimetable, DeltaTriggerTimetable
            from airflow.sdk import CronDataIntervalTimetable, DeltaDataIntervalTimetable
            from airflow.sdk.exceptions import AirflowTimetableInvalid
            import os

            data = os.environ["AIRFLOW__SCHEDULER__CREATE_CRON_DATA_INTERVALS"] == "true"
            cron = DAG("quarterly", schedule="@quarterly").timetable
            assert isinstance(cron, CronDataIntervalTimetable if data else CronTriggerTimetable)
            assert cron.expression == "0 0 1 */3 *"
            cron.validate()
            for delta in (timedelta(hours=2), relativedelta(months=1)):
                table = DAG("offset", schedule=delta).timetable
                assert isinstance(table, DeltaDataIntervalTimetable if data else DeltaTriggerTimetable)
                assert table.delta == delta
                table.validate()
            for expression in (
                "0 22-2 * * *", "0 22-2/2 * nov-feb fri-mon", "0 0 25-L * *",
                "0 20 * * mon-fri", "0 20 * * * 55", "0 20 * * * 55 2030",
                "0/15 * * * L5", "0 0 * * * 0 2020/5", "R(10-20) * * * *",
            ):
                for cls in (CronTriggerTimetable, CronDataIntervalTimetable):
                    schedule = cls(expression, "UTC")
                    schedule.validate()
                    assert schedule.expression == expression
            for table in (
                CronDataIntervalTimetable("61 * * * *", "UTC"),
                CronTriggerTimetable("0 24-2 * * *", "UTC"),
                CronDataIntervalTimetable("0 22-2/0 * * *", "UTC"),
                CronTriggerTimetable("bad cron", "UTC"),
                CronTriggerTimetable("0 0 * * * 0 2100", "UTC"),
                CronTriggerTimetable("0 0 * * 5L", "UTC"),
                DeltaTriggerTimetable(timedelta(0)),
                DeltaDataIntervalTimetable(relativedelta(months=-1)),
            ):
                try:
                    table.validate()
                except AirflowTimetableInvalid:
                    continue
                raise AssertionError(table)
            """),
        ],
        env={**env, "AIRFLOW__SCHEDULER__CREATE_CRON_DATA_INTERVALS": interval},
        check=True,
        timeout=60,
    )
