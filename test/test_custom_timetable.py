import json
import os
import sqlite3
import subprocess
import sys
from contextlib import closing
from pathlib import Path

import pytest


@pytest.mark.differential
@pytest.mark.parametrize("combined", [False, True])
@pytest.mark.parametrize("directory", [False, True])
def test_plugin_timetable(
    tmp_path, compat_runtime, migrated_db_factory, combined, directory
):
    plugins = tmp_path / "plugins"
    plugins.mkdir()
    if not directory:
        dist = tmp_path / "report_schedule-1.0.dist-info"
        dist.mkdir()
        (dist / "METADATA").write_text("Name: report-schedule\nVersion: 1.0\n")
        (dist / "entry_points.txt").write_text(
            "[airflow.plugins]\nreports = report_schedule:ReportPlugin\n"
        )
    ((plugins if directory else tmp_path) / "report_schedule.py").write_text("""
from airflow.plugins_manager import AirflowPlugin
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.timetables.base import DataInterval, Timetable

class Report(Timetable, BaseTimetable):
    periodic = False
    can_be_scheduled = False
    description = "Reporting window"

    def __init__(self, hours=1, labels=()):
        self.hours = hours
        self.labels = labels

    @property
    def summary(self):
        return f"{self.labels[0]} over {self.hours} hours"

    def serialize(self):
        return {"interval": {"hours": self.hours}, "labels": self.labels}

    @classmethod
    def deserialize(cls, data):
        return cls(data["interval"]["hours"], data["labels"])

    def next_dagrun_info(self, *, last_automated_data_interval, restriction):
        return None

    def infer_manual_data_interval(self, *, run_after):
        return DataInterval(run_after.subtract(hours=self.hours), run_after)

class ReportPlugin(AirflowPlugin):
    name = "reports"
    timetables = [Report]
""")
    folder = tmp_path / "dags"
    folder.mkdir()
    probe = folder / "report.py"
    source = (Path(__file__).parent / "probes/dags/bundle_test_probe.py").read_text()
    probe.write_text(
        source[: source.index("with DAG")]
        + """
from report_schedule import Report
from airflow.sdk import Asset, AssetOrTimeSchedule
schedule = Report(7, ("west", "east"))
if os.environ["COMBINED"] == "True":
    schedule = AssetOrTimeSchedule(assets=Asset("report-input"), timetable=schedule)
dag = DAG("report", schedule=schedule)
"""
        + source[source.index("if __name__") :].replace(
            "dag.test(**options)",
            'dag.test(use_executor=os.environ["DAG_TEST_NATIVE"]=="True", **options)',
        )
    )

    def collect(native):
        if native:
            python, _, env = compat_runtime
        else:
            python = sys.executable
            env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
        home = tmp_path / str(native)
        env = dict(
            env,
            AIRFLOW_HOME=str(home),
            PYTHONPATH=str(tmp_path),
            AIRFLOW__CORE__PLUGINS_FOLDER=str(plugins),
            AIRFLOW__CORE__DAGS_FOLDER=str(folder),
            AIRFLOW__CORE__LOAD_EXAMPLES="False",
            AIRFLOW__CORE__EXECUTOR="LocalExecutor",
            DAG_TEST_NATIVE=str(native),
            COMBINED=str(combined),
            BUNDLE_TEST_DATE="2024-03-02T12:34:00+00:00",
        )
        database = migrated_db_factory.prepare(home, env)
        subprocess.run([python, probe], env=env, cwd=home, check=True, timeout=90)
        with closing(sqlite3.connect(database)) as db:
            data, *metadata = (
                db.execute("""SELECT s.data, d.timetable_type, d.timetable_summary,
                d.timetable_description, d.timetable_periodic, r.data_interval_start, r.data_interval_end
                FROM serialized_dag s JOIN dag d USING(dag_id) JOIN dag_run r USING(dag_id)""").fetchone()
            )
            return json.loads(data)["dag"]["timetable"], metadata

    stock = collect(False)
    assert collect(True) == stock
