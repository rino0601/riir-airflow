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


def test_production_activation_registers_native_state_module_and_contract():
    report = _child(
        """
import importlib
import json
import sys
import warnings

from riir_airflow import _lowlevel
from riir_airflow._bootstrap import activate

import airflow.utils.state as upstream_state
import airflow.exceptions

upstream_module = sys.modules["airflow.utils.state"]
upstream_task_state = upstream_state.TaskInstanceState
exception_module = sys.modules["airflow.exceptions"]

modules = _lowlevel.airflow_module_replacements()
state = modules["airflow.utils.state"]
activate()

import airflow.utils
import airflow.utils.state as imported_state
from airflow.executors.base_executor import State as consumer_state
from airflow.jobs.job import JobState as canonical_job_state
from airflow.sdk.api.datamodels import _generated
from airflow.utils.state import JobState, State, TaskInstanceState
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

activate()
print(
    json.dumps(
        {
            "production_registry": list(modules) == ["airflow.utils.state"]
            and _lowlevel.airflow_module_replacements()["airflow.utils.state"] is state,
            "module_identity": state is imported_state
            is sys.modules["airflow.utils.state"]
            is airflow.utils.state,
            "rust_module": type(state).__name__ == "module"
            and state.__name__ == "airflow.utils.state"
            and not hasattr(state, "__file__"),
            "parent_identity": importlib.import_module("airflow.utils").state is state,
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
                and enum_class.__module__ == "airflow.utils.state"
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
            "consumer_identity": consumer_state is State
            and TypeAdapter(task).validate_python("success") is task.SUCCESS,
            "job_state_compat": compat_job_state is canonical_job_state
            and len(caught) == 1
            and issubclass(caught[0].category, DeprecationWarning),
            "not_upstream_reexport": upstream_module is not state
            and task is not upstream_task_state,
            "upstream_fallback": sys.modules["airflow.exceptions"] is exception_module
            and hasattr(_generated, "__file__")
            and _generated.DagRunState is not state.DagRunState,
            "idempotent": sys.modules["airflow.utils.state"] is state,
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_activation_updates_lazy_cache_and_keeps_unmapped_upstream_modules():
    report = _child(
        """
import importlib
import json
import sys
from types import ModuleType

from airflow.sdk import DagRunState
from airflow.sdk.api.datamodels import _generated
from riir_airflow._bootstrap import activate

sdk = sys.modules["airflow.sdk"]
path = _generated.__name__
exception_module = sys.modules["airflow.exceptions"]
lazy_imports = vars(sdk)["__lazy_imports"]
cached_before = vars(sdk).get("DagRunState") is DagRunState
unaccessed_before = "TaskInstanceState" not in vars(sdk)

replacement = ModuleType(path)
replacement.DagRunState = object()
replacement.TaskInstanceState = object()
activate({path: replacement})

second = ModuleType(path)
activate({path: second})

print(
    json.dumps(
        {
            "module_identity": sys.modules[path] is replacement,
            "parent_identity": importlib.import_module(
                "airflow.sdk.api.datamodels"
            )._generated
            is replacement,
            "preconditions": cached_before and unaccessed_before,
            "cache_invalidated": "DagRunState" not in vars(sdk),
            "lazy_mapping_kept": vars(sdk)["__lazy_imports"] is lazy_imports
            and lazy_imports["DagRunState"] == ".api.datamodels._generated"
            and lazy_imports["TaskInstanceState"] == ".api.datamodels._generated",
            "cached_symbol_resolved": importlib.import_module("airflow.sdk").DagRunState
            is replacement.DagRunState
            and vars(sdk)["DagRunState"] is replacement.DagRunState,
            "unaccessed_symbol_resolved": importlib.import_module(
                "airflow.sdk"
            ).TaskInstanceState
            is replacement.TaskInstanceState,
            "upstream_fallback": sys.modules["airflow.exceptions"]
            is exception_module,
            "idempotent": sys.modules[path] is replacement
            and sys.modules[path] is not second,
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_plain_airflow_import_does_not_activate_riir():
    report = _child(
        """
import json
import sys

import airflow.exceptions
import airflow.sdk
import airflow.utils.state as upstream

riir_modules = [name for name in sys.modules if name.startswith("riir_airflow")]
before = sys.modules["airflow.utils.state"]
exception_module = sys.modules["airflow.exceptions"]

from riir_airflow._bootstrap import activate

activate()
print(
    json.dumps(
        {
            "no_riir_before": riir_modules == [],
            "upstream_state_before": hasattr(before, "__file__"),
            "native_state_after": sys.modules["airflow.utils.state"] is not before
            and not hasattr(sys.modules["airflow.utils.state"], "__file__"),
            "unmapped_unchanged": sys.modules["airflow.exceptions"]
            is exception_module,
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_native_scheduler_path_registers_state_before_airflow_consumers():
    report = _child(
        """
import json
import sys

import riir_airflow.scheduler
from airflow.utils.state import State, TaskInstanceState

state = sys.modules["airflow.utils.state"]
print(
    json.dumps(
        {
            "registered": state.__name__ == "airflow.utils.state"
            and not hasattr(state, "__file__"),
            "parent": __import__("airflow.utils", fromlist=["state"]).state is state,
            "state_identity": State.SUCCESS is TaskInstanceState.SUCCESS,
            "color": State.color(TaskInstanceState.SUCCESS) == "green",
        }
    )
)
"""
    )
    assert all(report.values()), report
