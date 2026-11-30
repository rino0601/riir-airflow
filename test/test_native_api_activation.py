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
timetable = modules["airflow.sdk.bases.timetable"]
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
            "production_registry": sorted(modules)
            == ["airflow.sdk.bases.timetable", "airflow.sdk.bases.xcom", "airflow.utils.state"]
            and _lowlevel.airflow_module_replacements()["airflow.utils.state"] is state
            and _lowlevel.airflow_module_replacements()["airflow.sdk.bases.timetable"]
            is timetable,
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
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.utils.state import State, TaskInstanceState

state = sys.modules["airflow.utils.state"]
timetable = sys.modules["airflow.sdk.bases.timetable"]
print(
    json.dumps(
        {
            "registered": state.__name__ == "airflow.utils.state"
            and not hasattr(state, "__file__"),
            "parent": __import__("airflow.utils", fromlist=["state"]).state is state,
            "state_identity": State.SUCCESS is TaskInstanceState.SUCCESS,
            "color": State.color(TaskInstanceState.SUCCESS) == "green",
            "timetable": timetable.BaseTimetable is BaseTimetable
            and not hasattr(timetable, "__file__")
            and sys.modules["airflow.sdk.definitions.dag"].BaseTimetable is BaseTimetable,
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_native_timetable_module_registers_subclassable_contract():
    report = _child(
        """
import json
import sys

import airflow.sdk
import airflow.sdk.bases.timetable as upstream_timetable

upstream_module = sys.modules["airflow.sdk.bases.timetable"]
upstream_base = upstream_timetable.BaseTimetable

from riir_airflow import _lowlevel
from riir_airflow._bootstrap import activate

modules = _lowlevel.airflow_module_replacements()
timetable = modules["airflow.sdk.bases.timetable"]
activate()

import importlib
import airflow.providers.standard.operators.empty as provider_empty
import airflow.sdk.bases.timetable as imported_timetable
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.sdk.definitions.asset import Asset
from airflow.sdk.definitions.dag import DAG
from airflow.sdk.definitions.timetables.assets import AssetOrTimeSchedule
from airflow.sdk.definitions.timetables.interval import CronDataIntervalTimetable
from airflow.sdk.definitions.timetables.simple import ContinuousTimetable, NullTimetable
from airflow.sdk.definitions.timetables.trigger import CronTriggerTimetable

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
cached_sdk_timetable = airflow.sdk.CronTriggerTimetable
cached_sdk_class = vars(airflow.sdk)["CronTriggerTimetable"]

print(
    json.dumps(
        {
            "module_identity": imported_timetable is timetable
            is sys.modules["airflow.sdk.bases.timetable"]
            is importlib.import_module("airflow.sdk.bases").timetable,
            "rust_module": type(timetable).__name__ == "module"
            and timetable.__name__ == "airflow.sdk.bases.timetable"
            and not hasattr(timetable, "__file__"),
            "not_upstream_reexport": upstream_module is not timetable
            and upstream_base is not BaseTimetable
            and hasattr(upstream_module, "__file__"),
            "class_identity": timetable.BaseTimetable is BaseTimetable
            and BaseTimetable.__module__ == "airflow.sdk.bases.timetable"
            and BaseTimetable.__qualname__ == "BaseTimetable",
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
            "real_subclasses": issubclass(NullTimetable, BaseTimetable)
            and NullTimetable.can_be_scheduled is False
            and ContinuousTimetable.active_runs_limit == 1
            and issubclass(CronTriggerTimetable, BaseTimetable)
            and isinstance(CronTriggerTimetable("0 0 * * *", timezone="UTC"), BaseTimetable)
            and issubclass(CronDataIntervalTimetable, BaseTimetable)
            and isinstance(CronDataIntervalTimetable("0 0 * * *", "UTC"), BaseTimetable),
            "attrs_subclass": isinstance(combo, BaseTimetable)
            and combo.active_runs_limit == 2
            and combo.can_be_scheduled is False,
            "dag_parsing": dag.timetable is custom
            and isinstance(dag.timetable, BaseTimetable)
            and sys.modules["airflow.sdk.definitions.dag"].BaseTimetable is BaseTimetable,
            "cached_sdk_identity": cached_sdk_class is cached_sdk_timetable
            and issubclass(cached_sdk_timetable, BaseTimetable),
            "provider_fallback": hasattr(provider_empty, "__file__")
            and sys.modules[provider_empty.__name__] is provider_empty,
            "idempotent": sys.modules["airflow.sdk.bases.timetable"] is timetable,
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_timetable_import_order_keeps_eager_consumer_identity():
    report = _child(
        """
import importlib
import json
import sys

import airflow.sdk.bases.timetable as upstream_timetable
from airflow.sdk.definitions.dag import DAG

dag_module = sys.modules["airflow.sdk.definitions.dag"]
eager_base = dag_module.BaseTimetable

from riir_airflow._bootstrap import activate

activate()
from airflow.sdk.bases.timetable import BaseTimetable

fresh_module = importlib.import_module("airflow.sdk.definitions.timetables.events")

print(
    json.dumps(
        {
            "module_replaced": sys.modules["airflow.sdk.bases.timetable"] is not upstream_timetable
            and not hasattr(sys.modules["airflow.sdk.bases.timetable"], "__file__"),
            "native_class": BaseTimetable is not upstream_timetable.BaseTimetable
            and BaseTimetable.__module__ == "airflow.sdk.bases.timetable",
            "eager_consumer_kept": dag_module.BaseTimetable is eager_base
            is upstream_timetable.BaseTimetable,
            "fresh_consumer_native": fresh_module.BaseTimetable is BaseTimetable,
            "plain_upstream_kept": hasattr(upstream_timetable, "__file__")
            and issubclass(DAG("plain_dag").timetable.__class__, eager_base),
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_native_timetable_heap_type_participates_in_gc():
    report = _child(
        """
import gc
import json
import weakref

from riir_airflow._bootstrap import activate

activate()
from airflow.sdk.bases.timetable import BaseTimetable


def make_cycle():
    class CyclicTimetable(BaseTimetable):
        pass

    timetable = CyclicTimetable()
    CyclicTimetable.singleton = timetable
    return weakref.ref(CyclicTimetable), weakref.ref(timetable)


gc.collect()
class_ref, instance_ref = make_cycle()
gc.collect()
print(
    json.dumps(
        {
            "class_collected": class_ref() is None,
            "instance_collected": instance_ref() is None,
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_native_xcom_module_keeps_sdk_and_provider_identity():
    report = _child(
        """
import importlib
import json
import sys

import airflow.sdk
from airflow.sdk import BaseXCom as upstream_base
from airflow.sdk.bases import xcom as upstream_module

from riir_airflow import _lowlevel
from riir_airflow._bootstrap import activate

path = "airflow.sdk.bases.xcom"
native = _lowlevel.airflow_module_replacements()[path]
activate()
activate()

from airflow.jobs import triggerer_job_runner
from airflow.models import BaseXCom as model_base
from airflow.providers.common.io.xcom.backend import XComObjectStorageBackend
from airflow.sdk import BaseXCom
from airflow.sdk.bases import xcom
from airflow.sdk.execution_time import comms, task_runner

print(
    json.dumps(
        {
            "module_identity": xcom is native
            is sys.modules[path]
            is importlib.import_module("airflow.sdk.bases").xcom
            is _lowlevel.airflow_module_replacements()[path],
            "native_class": xcom is not upstream_module
            and not hasattr(xcom, "__file__")
            and BaseXCom is not upstream_base
            and BaseXCom is model_base is task_runner.BaseXCom is xcom.BaseXCom,
            "provider_dispatch": issubclass(XComObjectStorageBackend, BaseXCom)
            and not xcom._is_legacy_xcom_backend(XComObjectStorageBackend),
            "upstream_transport": xcom.SetXCom is comms.SetXCom
            and xcom.XComResult is comms.XComResult,
            "trigger_context": triggerer_job_runner._current_trigger_ti
            is xcom._current_trigger_ti,
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_native_xcom_dispatches_async_trigger_write_to_configured_provider():
    report = _child(
        """
import asyncio
import json
import os
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from uuid import uuid4

from riir_airflow._bootstrap import activate

with TemporaryDirectory() as storage:
    os.environ["AIRFLOW__COMMON_IO__XCOM_OBJECTSTORAGE_PATH"] = f"file://{storage}"
    os.environ["AIRFLOW__COMMON_IO__XCOM_OBJECTSTORAGE_THRESHOLD"] = "0"
    os.environ["AIRFLOW__CORE__XCOM_BACKEND"] = (
        "airflow.providers.common.io.xcom.backend.XComObjectStorageBackend"
    )
    activate()

    from airflow.jobs.triggerer_job_runner import _current_trigger_ti
    from airflow.providers.common.io.xcom.backend import XComObjectStorageBackend
    from airflow.sdk.bases.xcom import BaseXCom
    from airflow.sdk.execution_time import task_runner
    from airflow.sdk.execution_time.comms import GetXCom, SetXCom, XComResult
    from airflow.sdk.execution_time.xcom import XCom

    ti = SimpleNamespace(
        id=uuid4(), dag_id="dag", task_id="task", run_id="run",
        map_index=None, region_id=uuid4(), region_index=3,
    )

    class Comms:
        stored = None

        async def asend(self, message):
            assert asyncio.current_task() is caller
            if isinstance(message, SetXCom):
                assert message.map_index == -1
                self.stored = message.value
            else:
                assert isinstance(message, GetXCom)
                return XComResult(key=message.key, value=self.stored)

    task_runner.SUPERVISOR_COMMS = comms = Comms()
    coordinates = dict(dag_id=ti.dag_id, task_id=ti.task_id, run_id=ti.run_id)

    async def round_trip():
        global caller
        caller = asyncio.current_task()
        token = _current_trigger_ti.set(ti)
        try:
            await XCom.aset("a/key", {"value": 1}, **coordinates)
        finally:
            _current_trigger_ti.reset(token)
        return await XCom.aget_one(key="a/key", **coordinates)

    print(
        json.dumps(
            {
                "activated_backend": XCom is XComObjectStorageBackend
                and issubclass(XCom, BaseXCom),
                "round_trip": asyncio.run(round_trip()) == {"value": 1},
                "trigger_write_path": comms.stored.endswith(
                    f"/dag/run/task/ti-{ti.id}/a%2Fkey.json"
                ),
            }
        )
    )
"""
    )
    assert all(report.values()), report
