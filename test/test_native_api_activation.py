import json
import subprocess
import sys


def _child(code: str) -> dict:
    result = subprocess.run(
        [sys.executable, "-c", code],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    return json.loads(result.stdout.strip().splitlines()[-1])


def test_airflow_state_contract():
    report = _child(
        """
import json
import warnings

import riir_airflow.scheduler
from airflow.utils import state
from airflow.utils.state import State, TaskInstanceState
from pydantic import TypeAdapter

EXPECTED_ENUMS = {
    "CallbackState": {
        "SCHEDULED": "scheduled",
        "PENDING": "pending",
        "QUEUED": "queued",
        "RUNNING": "running",
        "SUCCESS": "success",
        "FAILED": "failed",
    },
    "TerminalTIState": {
        "SUCCESS": "success",
        "FAILED": "failed",
        "SKIPPED": "skipped",
        "UPSTREAM_FAILED": "upstream_failed",
        "REMOVED": "removed",
    },
    "IntermediateTIState": {
        "SCHEDULED": "scheduled",
        "QUEUED": "queued",
        "RESTARTING": "restarting",
        "UP_FOR_RETRY": "up_for_retry",
        "UP_FOR_RESCHEDULE": "up_for_reschedule",
        "DEFERRED": "deferred",
        "AWAITING_INPUT": "awaiting_input",
    },
    "TaskInstanceState": {
        "REMOVED": "removed",
        "SCHEDULED": "scheduled",
        "QUEUED": "queued",
        "RUNNING": "running",
        "SUCCESS": "success",
        "RESTARTING": "restarting",
        "FAILED": "failed",
        "UP_FOR_RETRY": "up_for_retry",
        "UP_FOR_RESCHEDULE": "up_for_reschedule",
        "UPSTREAM_FAILED": "upstream_failed",
        "SKIPPED": "skipped",
        "DEFERRED": "deferred",
        "AWAITING_INPUT": "awaiting_input",
    },
    "DagRunState": {
        "QUEUED": "queued",
        "RUNNING": "running",
        "SUCCESS": "success",
        "FAILED": "failed",
    },
    "DagSchedulingState": {
        "ACTIVE": "active",
        "DRAINING": "draining",
        "PAUSED": "paused",
    },
}

EXPECTED_COLORS = {
    None: "lightblue",
    TaskInstanceState.QUEUED: "gray",
    TaskInstanceState.RUNNING: "lime",
    TaskInstanceState.SUCCESS: "green",
    TaskInstanceState.RESTARTING: "violet",
    TaskInstanceState.FAILED: "red",
    TaskInstanceState.UP_FOR_RETRY: "gold",
    TaskInstanceState.UP_FOR_RESCHEDULE: "turquoise",
    TaskInstanceState.UPSTREAM_FAILED: "orange",
    TaskInstanceState.SKIPPED: "hotpink",
    TaskInstanceState.REMOVED: "lightgrey",
    TaskInstanceState.SCHEDULED: "tan",
    TaskInstanceState.DEFERRED: "mediumpurple",
    TaskInstanceState.AWAITING_INPUT: "darkorange",
}

task = TaskInstanceState
dag_run = state.DagRunState
constants = {
    "SUCCESS": task.SUCCESS,
    "RUNNING": task.RUNNING,
    "FAILED": task.FAILED,
    "REMOVED": task.REMOVED,
    "SCHEDULED": task.SCHEDULED,
    "QUEUED": task.QUEUED,
    "RESTARTING": task.RESTARTING,
    "UP_FOR_RETRY": task.UP_FOR_RETRY,
    "UP_FOR_RESCHEDULE": task.UP_FOR_RESCHEDULE,
    "UPSTREAM_FAILED": task.UPSTREAM_FAILED,
    "SKIPPED": task.SKIPPED,
    "DEFERRED": task.DEFERRED,
    "AWAITING_INPUT": task.AWAITING_INPUT,
}
finished = {task.SUCCESS, task.FAILED, task.SKIPPED, task.UPSTREAM_FAILED, task.REMOVED}
unfinished = {
    None,
    task.SCHEDULED,
    task.QUEUED,
    task.RUNNING,
    task.RESTARTING,
    task.UP_FOR_RETRY,
    task.UP_FOR_RESCHEDULE,
    task.DEFERRED,
    task.AWAITING_INPUT,
}

with warnings.catch_warnings(record=True) as caught:
    warnings.simplefilter("always")
    from airflow.utils.state import JobState as compat_job_state

print(
    json.dumps(
        {
            "enum_members": all(
                {
                    member.name: member.value
                    for member in getattr(state, enum_name)
                }
                == expected
                for enum_name, expected in EXPECTED_ENUMS.items()
            ),
            "enum_contract": all(
                isinstance(member, str)
                and str(member) == member.value
                and getattr(enum_class, member.name) is member
                and enum_class(member.value) is member
                for enum_name in EXPECTED_ENUMS
                for enum_class in [getattr(state, enum_name)]
                for member in enum_class
            ),
            "state_constants": State.NONE is None
            and all(getattr(State, name) is value for name, value in constants.items()),
            "state_sets": State.task_states == (None, *task)
            and State.dag_states
            == (dag_run.QUEUED, dag_run.SUCCESS, dag_run.RUNNING, dag_run.FAILED)
            and State.finished == finished
            and State.unfinished == unfinished
            and State.failed_states == {task.FAILED, task.UPSTREAM_FAILED}
            and State.success_states == {task.SUCCESS, task.SKIPPED}
            and State.adoptable_states
            == {task.QUEUED, task.RUNNING, task.RESTARTING}
            and State.finished_dr_states == {dag_run.SUCCESS, dag_run.FAILED}
            and State.unfinished_dr_states == {dag_run.QUEUED, dag_run.RUNNING},
            "state_conversions": State.state_color == EXPECTED_COLORS
            and State.color(task.SUCCESS) == "green"
            and State.color("success") == "green"
            and State.color("unknown") == "white"
            and State.color_fg(task.SUCCESS) == "white"
            and State.color_fg(task.FAILED) == "white"
            and State.color_fg(task.QUEUED) == "black",
            "validation": TypeAdapter(task).validate_python("success") is task.SUCCESS,
            "job_state_deprecation": compat_job_state.SUCCESS.value == "success"
            and len(caught) == 1
            and issubclass(caught[0].category, DeprecationWarning),
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_airflow_timetable_contract():
    report = _child(
        """
import json

import riir_airflow.scheduler
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.sdk.definitions.asset import Asset
from airflow.sdk.definitions.dag import DAG
from airflow.sdk.definitions.timetables.assets import AssetOrTimeSchedule

DEFAULTS = {
    "can_be_scheduled": True,
    "active_runs_limit": None,
    "asset_condition": None,
    "asset_triggered": False,
    "asset_gated": False,
    "partitioned_at_runtime": False,
}


class CustomTimetable(BaseTimetable):
    active_runs_limit = 2
    asset_gated = True

    def validate(self):
        self.validated = True


custom = CustomTimetable()
custom.can_be_scheduled = False
custom.asset_condition = "asset"
dag = DAG("native_timetable_dag", schedule=custom, max_active_runs=1)
dag.validate()
combo = AssetOrTimeSchedule(assets=Asset("a"), timetable=custom)
print(
    json.dumps(
        {
            "default_flags": all(
                getattr(BaseTimetable, name) is value
                and getattr(BaseTimetable(), name) is value
                for name, value in DEFAULTS.items()
            )
            and BaseTimetable().validate() is None,
            "subclass_override": custom.active_runs_limit == 2
            and custom.asset_gated is True
            and custom.can_be_scheduled is False
            and custom.asset_condition == "asset"
            and custom.asset_triggered is False
            and custom.partitioned_at_runtime is False
            and custom.validated is True,
            "asset_schedule": combo.active_runs_limit == 2
            and combo.can_be_scheduled is False,
        }
    )
)
"""
    )
    assert all(report.values()), report
