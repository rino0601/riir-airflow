import json
import subprocess
import sys

import pytest


def _child(code: str, *, cwd=None) -> dict:
    result = subprocess.run(
        [sys.executable, "-c", code],
        cwd=cwd,
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    return json.loads(result.stdout.strip().splitlines()[-1])


def test_airflow_state_contract(tmp_path, isolated_airflow):
    isolated_airflow("jobs/job.py")
    report = _child(
        """
import json
import warnings

from riir_airflow import _bootstrap

_bootstrap.activate()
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
            "job_state_deprecation": [(m.name, str(m)) for m in compat_job_state]
            == [("RUNNING", "running"), ("SUCCESS", "success"),
                ("RESTARTING", "restarting"), ("FAILED", "failed")]
            and compat_job_state("success") is state.JobState.SUCCESS
            and len(caught) == 1
            and issubclass(caught[0].category, DeprecationWarning),
        }
    )
)
""",
        cwd=tmp_path,
    )
    assert all(report.values()), report


def test_airflow_timetable_contract():
    report = _child(
        """
import inspect
import json

from riir_airflow import _bootstrap

_bootstrap.activate()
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


class ValidationMixin:
    def validate(self):
        self.validated = True
        return super().validate()


class CustomTimetable(ValidationMixin, BaseTimetable):
    active_runs_limit = 2
    asset_gated = True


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
            ),
            "default_validation": BaseTimetable().validate() is None
            and BaseTimetable.validate(custom) is None
            and BaseTimetable.validate(self=custom) is None
            and str(inspect.signature(BaseTimetable.validate)) == "(self)"
            and str(inspect.signature(BaseTimetable().validate)) == "()",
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


def test_native_context_module_public_contract():
    report = _child(
        """
import json
import os
import typing

import jinja2
import jinja2.nativetypes

from riir_airflow import _bootstrap

_bootstrap.activate()
import airflow.sdk.definitions.context as context
from airflow.providers.common.compat.sdk import context_merge as provider_merge
from airflow.sdk import DAG, Context, get_current_context, get_parsing_context

CONTEXT_KEYS = {
    "conn",
    "dag",
    "dag_run",
    "data_interval_end",
    "data_interval_start",
    "outlet_events",
    "ds",
    "ds_nodash",
    "expanded_ti_count",
    "exception",
    "inlets",
    "inlet_events",
    "logical_date",
    "loop",
    "macros",
    "map_index_template",
    "outlets",
    "params",
    "partition_key",
    "partition_date",
    "prev_data_interval_start_success",
    "prev_data_interval_end_success",
    "prev_start_date_success",
    "prev_end_date_success",
    "reason",
    "run_id",
    "task",
    "task_reschedule_count",
    "task_instance",
    "task_instance_key_str",
    "task_state_store",
    "asset_state_store",
    "templates_dict",
    "test_mode",
    "ti",
    "triggering_asset_events",
    "try_number",
    "ts",
    "ts_nodash",
    "ts_nodash_with_tz",
    "var",
}

merged = {"ds": "old"}
provider_context = {"ds": "old"}
empty = {}
env = jinja2.Environment()
env.globals["extra"] = "GLOBAL"
template = env.from_string("{{ ds }}-{{ extra }}")
rendered = {"ds": "D"}
native_template = jinja2.nativetypes.NativeEnvironment().from_string("{{ value }}")

os.environ["_AIRFLOW_PARSING_CONTEXT_DAG_ID"] = "dag"
os.environ["_AIRFLOW_PARSING_CONTEXT_TASK_ID"] = "task"
parsed = get_parsing_context()
del os.environ["_AIRFLOW_PARSING_CONTEXT_DAG_ID"]
del os.environ["_AIRFLOW_PARSING_CONTEXT_TASK_ID"]

print(
    json.dumps(
        {
            "sdk_aliases": Context is context.Context
            and get_current_context is context.get_current_context
            and get_parsing_context is context.get_parsing_context,
            "typed_dict": typing.is_typeddict(Context)
            and Context() == {}
            and Context(ds="D") == {"ds": "D"}
            and Context.__required_keys__ == frozenset(),
            "context_keys": set(Context.__annotations__) == CONTEXT_KEYS
            and set(Context.__optional_keys__) == CONTEXT_KEYS,
            "known_keys": type(context.KNOWN_CONTEXT_KEYS) is set
            and context.KNOWN_CONTEXT_KEYS == CONTEXT_KEYS - {"loop"},
            "context_merge": context.context_merge(merged, {"ti": "native"}, ds="new")
            is None
            and merged == {"ds": "new", "ti": "native"},
            "provider_merge": provider_merge(provider_context, {"ti": "provider"}) is None
            and provider_context == {"ds": "old", "ti": "provider"},
            "empty_merge": context.context_merge(empty, {"ti": "ignored"}) is None
            and empty == {},
            "parsing_context": parsed.dag_id == "dag"
            and parsed.task_id == "task"
            and parsed._fields == ("dag_id", "task_id")
            and isinstance(parsed, tuple)
            and get_parsing_context() == (None, None),
            "render_string": context.render_template(template, rendered, native=False)
            == "D-GLOBAL"
            and context.render_template_to_string(template, {"ds": "D"}) == "D-GLOBAL"
            and rendered == {"ds": "D"},
            "render_native": context.render_template(
                native_template, {"value": 42}, native=True
            )
            == 42
            and context.render_template_as_native(native_template, {"value": 42}) == 42,
            "dag_imports": DAG("native_context_dag", schedule=None).dag_id
            == "native_context_dag",
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_native_context_execution_handoff():
    report = _child(
        """
import importlib
import json
from collections.abc import Mapping, Sequence
from types import SimpleNamespace

from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.sdk import NEVER_EXPIRE, Asset, get_current_context
from airflow.sdk.execution_time import context as execution_context
from airflow.sdk.execution_time.context import set_current_context
from airflow.providers.common.compat.sdk import context_to_airflow_vars
from airflow.providers.standard.operators.python import PythonOperator



def missing():
    try:
        get_current_context()
    except RuntimeError:
        return True
    return False


outer = {"ti": "outer"}
inner = {"ti": "inner"}
before = missing()
with set_current_context(outer):
    current = get_current_context() is outer
    with set_current_context(inner):
        nested = get_current_context() is inner
    restored = get_current_context() is outer
try:
    with set_current_context(outer):
        raise ValueError("task failed")
except ValueError:
    after = missing()

public = importlib.import_module("airflow.sdk.execution_time.context")
outlet_events = execution_context.context_get_outlet_events(outer)
asset = Asset(name="context_asset", uri="test://context")
outlet_events[asset].add_partitions(["first", "second"])
outlet_events[asset].extra["rows"] = 4
inlets = execution_context.InletEventsAccessors([asset])
environment = context_to_airflow_vars(
    {"task_instance": SimpleNamespace(task_id="sample_task", try_number=2)},
    in_env_var_format=True,
)

print(
    json.dumps(
        {
            "public_imports": public is execution_context
            and set_current_context is public.set_current_context,
            "provider_function": context_to_airflow_vars
            is public.context_to_airflow_vars,
            "provider_import": PythonOperator.__name__ == "PythonOperator",
            "public_constant": NEVER_EXPIRE is public.NEVER_EXPIRE,
            "outlet_accessor": outlet_events is execution_context.context_get_outlet_events(outer),
            "asset_events": isinstance(outlet_events, Mapping)
            and list(outlet_events) == [asset]
            and outlet_events.for_asset(name=asset.name, uri=asset.uri).extra
            == {"rows": 4}
            and outlet_events[asset].partition_keys == {"first", "second"}
            and list(inlets) == [asset]
            and isinstance(inlets[asset], Sequence),
            "context_env": environment["AIRFLOW_CTX_TASK_ID"] == "sample_task"
            and environment["AIRFLOW_CTX_TRY_NUMBER"] == "2",
            "missing_before": before,
            "current": current,
            "nested": nested,
            "restored": restored,
            "missing_after": after,
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_stock_airflow_context_module_keeps_public_contract():
    report = _child(
        """
import json
import os
import typing

import jinja2
import jinja2.nativetypes

import airflow.sdk.definitions.context as context
from airflow.sdk import Context, get_current_context, get_parsing_context

try:
    get_current_context()
    missing = False
except RuntimeError:
    missing = True

os.environ["_AIRFLOW_PARSING_CONTEXT_DAG_ID"] = "dag"
os.environ["_AIRFLOW_PARSING_CONTEXT_TASK_ID"] = "task"
parsed = get_parsing_context()
del os.environ["_AIRFLOW_PARSING_CONTEXT_DAG_ID"]
del os.environ["_AIRFLOW_PARSING_CONTEXT_TASK_ID"]

template = jinja2.Environment().from_string("{{ ds }}")
native_template = jinja2.nativetypes.NativeEnvironment().from_string("{{ value }}")
empty = {}
context.context_merge(empty, {"ti": "ignored"})

print(
    json.dumps(
        {
            "aliases": Context is context.Context
            and get_current_context is context.get_current_context
            and get_parsing_context is context.get_parsing_context,
            "typeddict": typing.is_typeddict(Context)
            and Context(ds="D") == {"ds": "D"},
            "empty_merge": empty == {},
            "missing_context": missing,
            "parsing_context": parsed == ("dag", "task")
            and get_parsing_context() == (None, None),
            "render": context.render_template_to_string(template, {"ds": "D"}) == "D"
            and context.render_template_as_native(native_template, {"value": 42}) == 42,
        }
    )
)
"""
    )
    assert all(report.values()), report


@pytest.mark.parametrize("activate", [False, True], ids=["airflow", "riir"])
def test_core_timetable_contract(activate):
    activation = (
        "from riir_airflow import _bootstrap\n_bootstrap.activate()\n"
        if activate
        else ""
    )
    report = _child(
        activation
        + """
import datetime
import json
import pickle
import sys
from types import SimpleNamespace
from typing import is_typeddict

import pendulum

from airflow import timetables
from airflow.providers.standard.operators.latest_only import LatestOnlyOperator
from airflow.sdk import DAG, IdentityMapper
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.serialization.definitions.assets import (
    SerializedAssetBase,
    SerializedAssetNameRef,
    SerializedAssetUniqueKey,
    SerializedAssetUriRef,
)
from airflow.timetables.base import (
    DagRunInfo,
    DataInterval,
    PartitionMapperInfo,
    TimeRestriction,
    Timetable,
    compute_rollup_fingerprint,
)
from airflow.timetables.simple import NullTimetable
from airflow.utils.types import DagRunType

start = pendulum.datetime(2026, 2, 1)
end = start.add(days=1)
interval = DataInterval(start, end)
info = DagRunInfo.interval(start, end)
restriction = TimeRestriction(start, end, True)


class CustomTimetable(Timetable, BaseTimetable):
    def next_dagrun_info(self, *, last_automated_data_interval, restriction):
        if last_automated_data_interval == interval and restriction.catchup:
            return info
        return None


class Partitioned(CustomTimetable):
    partitioned = True

    def _decode_partition_date(self, partition_key):
        return pendulum.parse(partition_key)

    def get_partition_mapper(self, *, name="", uri=""):
        assert (name, uri) in {("z", "asset://z"), ("", "asset://a"), ("b", "")}
        return IdentityMapper()


class AssetCondition(SerializedAssetBase):
    def iter_assets(self):
        yield SerializedAssetUniqueKey(name="z", uri="asset://z"), self

    def iter_asset_refs(self):
        yield SerializedAssetNameRef(name="b")
        yield SerializedAssetUriRef(uri="asset://a")


custom = CustomTimetable()
partitioned = Partitioned()
partitioned.asset_condition = AssetCondition()
fingerprint = compute_rollup_fingerprint(partitioned)
event = SimpleNamespace(timestamp=datetime.datetime(2026, 2, 1, tzinfo=datetime.UTC))
events = [event]
single = list(custom.group_asset_events(events, end))
pending_batch = custom.group_asset_events(events=events, triggered_date=end)
custom.batch_asset_events = True
batch = list(pending_batch)
dag = DAG("native_core_timetable", schedule=CustomTimetable())
provider_task = LatestOnlyOperator(task_id="latest_only", dag=dag)
dag.validate()

scheduled = SimpleNamespace(
    next_dagrun_create_after=end,
    next_dagrun=start,
    next_dagrun_data_interval=interval,
    next_dagrun_partition_date=None,
    next_dagrun_partition_key=None,
)
partition_run = SimpleNamespace(run_after=end, partition_date=start, partition_key="2026-02-01")
deferred = Partitioned()
deferred.partitioned_at_runtime = True
null = NullTimetable()
print(
    json.dumps(
        {
            "module_and_tuple_identity": timetables.base is sys.modules["airflow.timetables.base"]
            and type(null.infer_manual_data_interval(run_after=start)) is DataInterval
            and type(pickle.loads(pickle.dumps(info))) is DagRunInfo
            and pickle.loads(pickle.dumps(info)) == (end, interval, None, None)
            and DagRunInfo.exact(at=start).data_interval == DataInterval.exact(at=start)
            and info.logical_date == start
            and DagRunInfo(end, None).logical_date is None
            and TimeRestriction._fields == ("earliest", "latest", "catchup")
            and is_typeddict(PartitionMapperInfo),
            "protocol_and_sdk": Timetable is not BaseTimetable
            and isinstance(custom, Timetable)
            and isinstance(null, Timetable)
            and dag.get_task("latest_only") is provider_task
            and dag.timetable.summary == "CustomTimetable"
            and custom.type_name == "__main__.CustomTimetable"
            and null.type_name == "NullTimetable"
            and isinstance(custom.asset_condition, SerializedAssetBase)
            and not custom.asset_condition
            and BaseTimetable.asset_condition is None,
            "dispatch": custom.next_dagrun_info_v2(last_dagrun_info=info, restriction=restriction) is info
            and custom.next_run_info_from_dag_model(dag_model=scheduled) == info
            and custom.run_info_from_dag_run(dag_run=partition_run)
            == DagRunInfo(end, None, start, "2026-02-01")
            and custom.generate_run_id(
                run_type=DagRunType.SCHEDULED, run_after=end, data_interval=interval, partition_key="example"
            )
            == f"scheduled__{end.isoformat()}",
            "asset_groups": single == [(start, events)]
            and isinstance(single[0][0], pendulum.DateTime)
            and batch == [(end, events)]
            and batch[0][1] is events
            and list(custom.group_asset_events([], end)) == [],
            "partitions": partitioned.resolve_partition_date("2026-02-01") == start
            and deferred.resolve_partition_date("invalid") is None
            and custom.resolve_partition_date("invalid") is None
            and compute_rollup_fingerprint(custom) == {}
            and list(fingerprint) == ["b|", "z|asset://z", "|asset://a"]
            and all(value == fingerprint["b|"] for value in fingerprint.values()),
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_native_hooks_module_preserves_provider_and_connection_contract():
    report = _child(
        """
import asyncio
import contextvars
import importlib
import inspect
import json
import os
import typing
import warnings

from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.hooks import base
from airflow.hooks.base import DiscoverableHook
from airflow.providers.standard.hooks.filesystem import FSHook
from airflow.sdk import BaseHook as SDKBaseHook, Connection
from airflow.sdk.bases import hook as sdk_hook
from airflow.sdk.exceptions import AirflowNotFoundException
from airflow.utils.deprecation_tools import DeprecatedImportWarning

with warnings.catch_warnings(record=True) as caught:
    warnings.simplefilter("always")
    from airflow.hooks.base import BaseHook

class CustomHook(DiscoverableHook):
    conn_name_attr = "custom_conn_id"
    default_conn_name = "custom_default"
    conn_type = "custom"
    hook_name = "Custom"

    @staticmethod
    def get_ui_field_behaviour():
        return {"hidden_fields": ["host"]}

os.environ["AIRFLOW_CONN_RIIR_NATIVE_FS"] = json.dumps(
    {"conn_type": "fs", "extra": {"path": "/tmp/riir-test"}}
)
connection = BaseHook.get_connection("riir_native_fs")
async_connection = asyncio.run(BaseHook.aget_connection("riir_native_fs"))
hook = BaseHook.get_hook("riir_native_fs", hook_params={"logger_name": "riir.test"})
async_hook = asyncio.run(BaseHook.aget_hook("riir_native_fs", {"logger_name": "riir.async"}))

prefix = contextvars.ContextVar("prefix")

class OverrideHook(BaseHook):
    @classmethod
    def get_connection(cls, conn_id):
        return super().get_connection(prefix.get() + conn_id)

    @classmethod
    async def aget_connection(cls, conn_id):
        ready = asyncio.Event()
        asyncio.get_running_loop().call_soon(ready.set)
        await ready.wait()
        return await super().aget_connection(prefix.get() + conn_id)

prefix.set("riir_native_")
override_hook = OverrideHook.get_hook("fs")
async_override_hook = asyncio.run(OverrideHook.aget_hook("fs"))

class CooperativeMixin:
    def __init__(self):
        super().__init__()
        self.initialized = True

class CooperativeHook(BaseHook, CooperativeMixin):
    pass

class PresetConnection(Connection):
    def get_hook(self, *, hook_params=None):
        return self

    def test_connection(self):
        return (
            BaseHook.get_connection(self.conn_id) is self
            and asyncio.run(BaseHook.aget_connection(self.conn_id)) is self,
            "preset",
        )

preset = PresetConnection(conn_id="riir_native_preset")
preset_result = Connection.test_connection(preset)
missing = 0
for lookup in (
    lambda: BaseHook.get_connection(preset.conn_id),
    lambda: asyncio.run(BaseHook.aget_connection(preset.conn_id)),
):
    try:
        lookup()
    except AirflowNotFoundException:
        missing += 1

try:
    BaseHook().get_conn()
except NotImplementedError:
    unimplemented = True
else:
    unimplemented = False

BaseHook.get_connection_form_widgets()["widget"] = "custom"

print(json.dumps({
    "replacement": base is importlib.import_module("airflow.hooks.base"),
    "sdk_module": sdk_hook is importlib.import_module("airflow.sdk.bases.hook"),
    "alias": BaseHook is SDKBaseHook is sdk_hook.BaseHook
    and any(item.category is DeprecatedImportWarning for item in caught),
    "protocol": typing.is_protocol(DiscoverableHook)
    and DiscoverableHook.__module__ == base.__name__
    and typing.get_type_hints(DiscoverableHook) == {
        "conn_name_attr": str, "default_conn_name": str, "conn_type": str, "hook_name": str
    }
    and CustomHook().get_ui_field_behaviour() == {"hidden_fields": ["host"]},
    "connection": type(connection) is type(async_connection) is Connection
    and connection.conn_id == async_connection.conn_id == "riir_native_fs",
    "preset": preset_result == (True, "preset") and missing == 2,
    "extension": CooperativeHook().initialized
    and CooperativeHook().log.name == "airflow.task.hooks.__main__.CooperativeHook"
    and unimplemented
    and BaseHook.get_connection_form_widgets() == BaseHook.get_ui_field_behaviour() == {}
    and inspect.iscoroutinefunction(BaseHook.aget_connection)
    and inspect.iscoroutinefunction(BaseHook.aget_hook),
    "override": isinstance(override_hook, FSHook) and isinstance(async_override_hook, FSHook),
    "provider": isinstance(hook, FSHook)
    and isinstance(async_hook, FSHook)
    and isinstance(hook, BaseHook)
    and hook.get_path() == async_hook.get_path() == "/tmp/riir-test"
    and hook.log.name == "airflow.task.hooks.riir.test"
    and async_hook.log.name == "airflow.task.hooks.riir.async",
}))
"""
    )
    assert all(report.values()), report


def test_plain_airflow_hook_alias_uses_upstream():
    report = _child(
        """
import json
import sys
import warnings

from airflow.sdk import BaseHook as SDKBaseHook

with warnings.catch_warnings(record=True) as caught:
    warnings.simplefilter("always")
    from airflow.hooks.base import BaseHook

print(json.dumps({
    "upstream": BaseHook is SDKBaseHook and "riir_airflow" not in sys.modules,
    "warning": any("airflow.hooks.base.BaseHook" in str(item.message) for item in caught),
}))
"""
    )
    assert all(report.values()), report


def test_sdk_interval_timetable_contract():
    _child(
        """
import json
import os
import pickle
from datetime import timedelta

import attrs
import pendulum
from dateutil.relativedelta import relativedelta

os.environ["AIRFLOW__SCHEDULER__CREATE_CRON_DATA_INTERVALS"] = "true"
from riir_airflow import _bootstrap

_bootstrap.activate()
import airflow.sdk as sdk
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.sdk.definitions.timetables import interval
from airflow.sdk.definitions.timetables.interval import (
    CronDataIntervalTimetable, Delta, DeltaDataIntervalTimetable,
)
from airflow.sdk.exceptions import AirflowTimetableInvalid
from airflow.serialization.serialized_objects import DagSerialization
from airflow.timetables.base import TimeRestriction

assert interval.CronDataIntervalTimetable is CronDataIntervalTimetable
assert interval.DeltaDataIntervalTimetable is DeltaDataIntervalTimetable
assert sdk.CronDataIntervalTimetable is CronDataIntervalTimetable
assert sdk.DeltaDataIntervalTimetable is DeltaDataIntervalTimetable
assert Delta == timedelta | relativedelta

cron = CronDataIntervalTimetable(expression="@daily", timezone="UTC")
assert isinstance(cron, BaseTimetable)
assert cron.expression == "0 0 * * *"
assert cron.can_be_scheduled
cron.validate()
assert attrs.evolve(cron, expression="@weekly") == CronDataIntervalTimetable("@weekly", "UTC")

class LocalDelta(DeltaDataIntervalTimetable):
    def validate(self):
        super().validate()
        self.validated = True

local = LocalDelta(relativedelta(months=1))
assert isinstance(local, BaseTimetable)
local.validate()
assert local.validated
for invalid in (CronDataIntervalTimetable("bad cron", "UTC"), LocalDelta(timedelta(0))):
    try:
        invalid.validate()
    except AirflowTimetableInvalid:
        pass
    else:
        raise AssertionError("invalid timetable was accepted")

delta = DeltaDataIntervalTimetable(delta=timedelta(hours=3))
for timetable in (cron, delta, DeltaDataIntervalTimetable(local.delta)):
    restored = pickle.loads(pickle.dumps(timetable))
    assert type(restored) is type(timetable)
    assert restored == timetable

start = pendulum.datetime(2025, 1, 1)
for start, schedule, end in (
    (start, "@daily", start.add(days=1)),
    (start, delta.delta, start.add(hours=3)),
    (start, local.delta, start.add(months=1)),
    (pendulum.datetime(2024, 1, 31), local.delta, pendulum.datetime(2024, 2, 29)),
    (pendulum.datetime(2025, 1, 31), local.delta, pendulum.datetime(2025, 2, 28)),
    (pendulum.datetime(2024, 2, 29), relativedelta(years=1), pendulum.datetime(2025, 2, 28)),
):
    dag = sdk.DAG("interval_contract", schedule=schedule, start_date=start)
    expected_type = CronDataIntervalTimetable if isinstance(schedule, str) else DeltaDataIntervalTimetable
    assert type(dag.timetable) is expected_type
    dag.timetable.validate()
    restored = DagSerialization.deserialize_dag(DagSerialization.serialize_dag(dag)).timetable
    restriction = TimeRestriction(earliest=start, latest=start, catchup=True)
    first = restored.next_dagrun_info(last_automated_data_interval=None, restriction=restriction)
    assert first.data_interval.start == start
    assert first.data_interval.end == first.run_after == end
print(json.dumps({}))
"""
    )


def test_sdk_interval_timetable_serialization():
    _child(
        """
import json

from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.sdk import DAG, CronDataIntervalTimetable
from airflow.serialization.serialized_objects import DagSerialization

dag = DAG("interval", schedule=CronDataIntervalTimetable("@daily", "UTC"))
restored = DagSerialization.deserialize_dag(DagSerialization.serialize_dag(dag)).timetable
assert restored.serialize() == {"expression": "0 0 * * *", "timezone": "UTC"}
print(json.dumps({}))
"""
    )


@pytest.mark.parametrize("activate", [False, True], ids=("stock", "native"))
def test_sdk_trigger_timetable_contract(activate):
    activation = (
        "from riir_airflow import _bootstrap\n_bootstrap.activate()\n"
        if activate
        else ""
    )
    _child(
        activation
        + """
import json
import pickle
from datetime import timedelta

import attrs
import pendulum
from dateutil.relativedelta import relativedelta

import airflow.sdk as sdk
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.sdk.definitions.timetables import trigger
from airflow.sdk.exceptions import AirflowTimetableInvalid
from airflow.serialization.serialized_objects import DagSerialization
from airflow.timetables.base import TimeRestriction

for name in (
    "CronTriggerTimetable", "DeltaTriggerTimetable",
    "MultipleCronTriggerTimetable", "CronPartitionTimetable",
):
    assert getattr(sdk, name) is getattr(trigger, name)

class CustomCron(sdk.CronTriggerTimetable):
    def validate(self):
        super().validate()
        self.validated = True

custom = CustomCron("@daily", "UTC")
custom.validate()
assert custom.validated and isinstance(custom, BaseTimetable)
assert attrs.evolve(custom, expression="@hourly").expression == "0 * * * *"
for construct, error in (
    (lambda: CustomCron("invalid", "UTC").validate(), AirflowTimetableInvalid),
    (lambda: sdk.DeltaTriggerTimetable(timedelta()).validate(), AirflowTimetableInvalid),
    (lambda: sdk.MultipleCronTriggerTimetable(timezone="UTC"), ValueError),
    (lambda: sdk.CronPartitionTimetable("@daily", timezone="UTC", run_offset=timedelta(days=1)), ValueError),
):
    try:
        construct()
    except error:
        pass
    else:
        raise AssertionError("invalid schedule accepted")

start = pendulum.datetime(2025, 1, 1)
lookback = relativedelta(hours=2)
schedules = (
    (sdk.CronTriggerTimetable("@daily", "UTC", interval=lookback, run_immediately=None), start.add(days=1)),
    (sdk.DeltaTriggerTimetable(timedelta(hours=3), interval=lookback), start.add(hours=3)),
    (
        sdk.MultipleCronTriggerTimetable("@daily", "@hourly", timezone="UTC",
                                         interval=lookback, run_immediately=timedelta(minutes=5)),
        start.add(hours=1),
    ),
    (sdk.CronPartitionTimetable("@daily", timezone="UTC", run_offset=-1, key_format="%Y-%m-%d"), None),
)
for schedule, next_tick in schedules:
    restored = pickle.loads(pickle.dumps(schedule))
    assert type(restored) is type(schedule) and restored == schedule
    dag = sdk.DAG("trigger_contract", schedule=schedule, start_date=start)
    assert dag.timetable is schedule
    restored = DagSerialization.deserialize_dag(DagSerialization.serialize_dag(dag)).timetable
    if isinstance(schedule, sdk.MultipleCronTriggerTimetable):
        assert restored.serialize()["run_immediately"] == 300.0
    elif type(schedule) is sdk.CronTriggerTimetable:
        assert restored.serialize()["run_immediately"] is None
    restriction = TimeRestriction(earliest=start, latest=start.add(days=1), catchup=True)
    if next_tick is None:
        first = restored.next_dagrun_info_v2(last_dagrun_info=None, restriction=restriction)
        assert first.run_after == start
        assert first.partition_date == start.subtract(days=1)
        assert first.partition_key == "2024-12-31"
    else:
        first = restored.next_dagrun_info(last_automated_data_interval=None, restriction=restriction)
        assert first.run_after == first.data_interval.end == start
        assert first.data_interval.start == start.subtract(hours=2)
        second = restored.next_dagrun_info(last_automated_data_interval=first.data_interval, restriction=restriction)
        assert second.run_after == next_tick
print(json.dumps({}))
"""
    )


def test_sdk_trigger_timetable_serialization():
    _child(
        """
import json

from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.sdk import DAG, CronTriggerTimetable
from airflow.serialization.serialized_objects import DagSerialization

dag = DAG("trigger", schedule=CronTriggerTimetable("@daily", "UTC", run_immediately=True))
restored = DagSerialization.deserialize_dag(DagSerialization.serialize_dag(dag)).timetable
assert restored.serialize()["run_immediately"] is True
print(json.dumps({}))
"""
    )


@pytest.mark.parametrize("activation", ["stock", "native"])
def test_sdk_asset_timetable_contract(activation):
    prelude = {
        "stock": "",
        "native": "from riir_airflow import _bootstrap\n_bootstrap.activate()\n",
    }[activation]
    _child(
        """
import os
os.environ["AIRFLOW__SCHEDULER__BATCH_ASSET_EVENTS"] = "false"
"""
        + prelude
        + """
import json
import pickle

import attrs
import pendulum
import pytest
import airflow.sdk as sdk
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.sdk.definitions.timetables import assets
from airflow.sdk.exceptions import AirflowTimetableInvalid
from airflow.serialization.serialized_objects import DagSerialization
from airflow.timetables.base import TimeRestriction

for name in (
    "AssetTriggeredTimetable", "PartitionedAssetTimetable", "PartitionedAtRuntime",
    "AssetAndTimeSchedule", "AssetOrTimeSchedule",
):
    assert getattr(sdk, name) is getattr(assets, name)

left = sdk.Asset("file://left")
right = sdk.Asset("file://right")
assert not sdk.AssetTriggeredTimetable(left | right).batch_asset_events
assert sdk.AssetTriggeredTimetable(left & right).batch_asset_events
with pytest.raises(AirflowTimetableInvalid):
    sdk.AssetTriggeredTimetable(left & right, batch_asset_events=False).validate()

os.environ["AIRFLOW__SCHEDULER__BATCH_ASSET_EVENTS"] = "true"
assert sdk.AssetTriggeredTimetable(left).batch_asset_events
assert not sdk.AssetTriggeredTimetable(left, batch_asset_events=False).batch_asset_events
os.environ["AIRFLOW__SCHEDULER__BATCH_ASSET_EVENTS"] = "false"

class CustomSchedule(sdk.AssetTriggeredTimetable):
    def get_batching_requirement(self):
        return super().get_batching_requirement() or "custom batching rule"

custom = CustomSchedule(left)
assert custom.batch_asset_events
assert sdk.AssetTriggeredTimetable.validate(self=custom) is None
with pytest.raises(AirflowTimetableInvalid):
    attrs.evolve(custom, batch_asset_events=False).validate()

assert not sdk.PartitionedAssetTimetable(left).batch_asset_events
assert sdk.PartitionedAssetTimetable(left & right).batch_asset_events

class CustomPartitionedSchedule(sdk.PartitionedAssetTimetable, CustomSchedule):
    pass

assert CustomPartitionedSchedule(left).batch_asset_events
with pytest.raises(AirflowTimetableInvalid):
    CustomPartitionedSchedule(left, batch_asset_events=False).validate()

rollup = sdk.RollupMapper(upstream_mapper=sdk.StartOfDayMapper(), window=sdk.DayWindow())
for mapper_options in (
    {"default_partition_mapper": rollup}, {"partition_mapper_config": {left: rollup}},
):
    partitioned = sdk.PartitionedAssetTimetable(left, **mapper_options)
    assert partitioned.batch_asset_events
    partitioned.validate()
    with pytest.raises(AirflowTimetableInvalid):
        attrs.evolve(partitioned, batch_asset_events=False).validate()

class LimitedSchedule(BaseTimetable):
    active_runs_limit = 2

limited = LimitedSchedule()
either = sdk.AssetOrTimeSchedule(assets=[left], timetable=limited)
both = sdk.AssetAndTimeSchedule(assets=(asset for asset in [left]), timetable=limited)
assert either.asset_condition == both.asset_condition == sdk.AssetAll(left)
condition = left | right
assert sdk.AssetOrTimeSchedule(assets=condition, timetable=limited).asset_condition is condition
assert sdk.AssetAndTimeSchedule(assets=condition, timetable=limited).asset_condition is condition
assert either.active_runs_limit == both.active_runs_limit == 2
limited.active_runs_limit = 3
limited.can_be_scheduled = False
assert either.active_runs_limit == 2 and either.can_be_scheduled
assert both.active_runs_limit == 3 and not both.can_be_scheduled

cron = sdk.CronTriggerTimetable("@daily", "UTC")
start = pendulum.datetime(2025, 1, 1)
for schedule in (
    sdk.AssetTriggeredTimetable(left & right),
    sdk.PartitionedAssetTimetable(left, partition_mapper_config={left: rollup}),
    sdk.PartitionedAtRuntime(),
    sdk.AssetOrTimeSchedule(assets=[left, right], timetable=cron),
    sdk.AssetAndTimeSchedule(assets=left & right, timetable=cron),
):
    schedule.validate()
    roundtrip = pickle.loads(pickle.dumps(schedule))
    assert type(roundtrip) is type(schedule)
    if schedule.asset_triggered:
        assert roundtrip.batch_asset_events == schedule.batch_asset_events
        assert roundtrip.get_batching_requirement() == schedule.get_batching_requirement()
    dag = sdk.DAG("asset_timetable_contract", schedule=schedule, start_date=start)
    assert dag.timetable is schedule
    restored = DagSerialization.deserialize_dag(DagSerialization.serialize_dag(dag)).timetable
    assert restored.asset_triggered == schedule.asset_triggered
    assert restored.asset_gated == schedule.asset_gated
    assert restored.partitioned_at_runtime == schedule.partitioned_at_runtime
    assert restored.can_be_scheduled == schedule.can_be_scheduled
    if schedule.asset_triggered:
        assert restored.batch_asset_events == schedule.batch_asset_events
    if isinstance(schedule, sdk.PartitionedAssetTimetable):
        assert restored.partitioned
        assert restored.get_partition_mapper(name=left.name, uri=left.uri).is_rollup
    if isinstance(schedule, (sdk.AssetOrTimeSchedule, sdk.AssetAndTimeSchedule)):
        restriction = TimeRestriction(earliest=start, latest=start, catchup=True)
        first = restored.next_dagrun_info(last_automated_data_interval=None, restriction=restriction)
        assert first.run_after == start
        assert first.data_interval.start == first.data_interval.end == start

print(json.dumps({}))
"""
    )


@pytest.mark.parametrize("activate", [False, True], ids=["airflow", "riir"])
def test_connection_conversion_contract(activate):
    report = _child(
        f"activate = {activate!r}\n"
        """
import asyncio
import importlib
import inspect
import json
import pickle
import sys
import warnings

if activate:
    from riir_airflow import _bootstrap

    _bootstrap.activate()

from airflow.providers.common.compat.sdk import Connection as ProviderConnection
from airflow.sdk import Connection
from airflow.sdk.definitions import connection
from airflow.sdk.exceptions import AirflowException, AirflowNotFoundException

from airflow.sdk.serde import deserialize, serialize
import pytest

empty = ProviderConnection(conn_id="empty")
assert repr(empty) == (
    "Connection(conn_id='empty', conn_type=None, description=None, host=None, "
    "schema=None, login=None, password=None, port=None, extra=None)"
)
for create in (
    lambda: Connection(),
    lambda: Connection("empty"),
    lambda: Connection(conn_id="empty", unknown=None),
    lambda: hash(empty),
):
    with pytest.raises(TypeError):
        create()

original = Connection(
    conn_id="example", conn_type="my_provider", host="https://Example.COM/a",
    login="user@domain", password="a:b", port=443, schema="a/b",
    extra='{"nested": {"number": 3}, "empty": ""}',
)
payload = serialize(original)
assert payload == {
    "__classname__": "airflow.sdk.definitions.connection.Connection",
    "__version__": 0,
    "__data__": {name: getattr(original, name) for name in (
        "conn_id", "conn_type", "description", "host", "schema", "login", "password", "port", "extra"
    )},
}
assert deserialize(payload) == original
uri = original.get_uri()
restored = Connection(conn_id="example", uri=uri)
async def convert():
    assert inspect.iscoroutinefunction(original.aget_uri)
    return await original.aget_uri(), await original.aextra_dejson()

async_uri, async_extra = asyncio.run(convert())
with warnings.catch_warnings(record=True) as caught:
    warnings.simplefilter("always")
    legacy_extra = original.get_extra_dejson()
try:
    Connection(conn_id="example", uri=uri, host=None)
except AirflowException:
    mixed_fields_rejected = True
else:
    mixed_fields_rejected = False

class ProbeConnection(Connection):
    def get_hook(self):
        return self

    # The hook resolves the in-memory connection by ID during its test.
    def test_connection(self):
        return Connection.get(self.conn_id) is self, "preset"

child = ProbeConnection(conn_id="example", uri=uri)
assert child == ProbeConnection.from_uri(uri, conn_id="example")
assert child != original
child.description = "updated"
assert child != ProbeConnection(conn_id="example", uri=uri)
probe = ProbeConnection(conn_id="riir_test_connection_preset")
test_result = Connection.test_connection(probe)
try:
    Connection.get(probe.conn_id)
except AirflowNotFoundException:
    preset_reset = True
else:
    preset_reset = False

print(json.dumps({
    "aliases": Connection is connection.Connection is ProviderConnection
    and importlib.import_module(connection.__name__) is connection,
    "plain_airflow": activate or "riir_airflow" not in sys.modules,
    "uri": uri.startswith("my-provider://https://user%40domain:a%3Ab@Example.COM%2Fa")
    and restored == original and uri == async_uri,
    "extras": async_extra == legacy_extra == original.extra_dejson
    and caught[0].category is DeprecationWarning,
    "json": Connection.from_json(original.as_json(), conn_id="example") == original
    and list(json.loads(original.as_json())) == [
        "conn_type", "host", "login", "password", "schema", "port", "extra",
    ],
    "pickle": pickle.loads(pickle.dumps(original)) == original,
    "mixed_fields_rejected": mixed_fields_rejected,
    "test_connection": test_result == (True, "preset") and preset_reset,
}))
"""
    )
    assert all(report.values()), report


def test_base_executor_activation_and_workload_contract():
    assert _child(
        """
import json
import sys
from pathlib import Path
from uuid import uuid4

from riir_airflow._bootstrap import activate

path = "airflow.executors.base_executor"
activate()

from airflow.executors import base_executor
from airflow.executors.base_executor import BaseExecutor, ExecutorLoader
from airflow.executors.executor_loader import ExecutorLoader as DefiningExecutorLoader
from airflow.executors.local_executor import LocalExecutor
from airflow.executors.workloads import BundleInfo, ExecuteTask, TaskInstanceDTO, WorkloadType
from airflow.executors.workloads.connection_test import TestConnection
from airflow.utils.state import TaskInstanceState

class Provider(BaseExecutor):
    supported_workload_types = frozenset({WorkloadType.EXECUTE_TASK, WorkloadType.TEST_CONNECTION})
    supports_task_instance_uuid = True

    def __init__(self):
        super().__init__(parallelism=2)
        self.submissions = []
        self.sync_count = 0

    def _process_workloads(self, workload_items):
        for workload in workload_items:
            key = self.get_workload_key(workload)
            del self.executor_queues[workload.type][key]
            self.running.add(key)
            self.submissions.append(key)

    def sync(self):
        self.sync_count += 1

def task(dag_id, name, priority):
    return ExecuteTask(
        ti=TaskInstanceDTO(
            id=uuid4(), dag_id=dag_id, task_id=name, run_id="manual",
            try_number=1, dag_version_id=uuid4(), pool_slots=1, priority_weight=priority,
        ),
        dag_rel_path=Path("tasks.py"),
        bundle_info=BundleInfo(name="dags", version=None),
        log_path=None,
        token="",
    )

executor = Provider()
low = task("first", "low", 1)
high = task("second", "high", 10)
tied = task("second", "tied", 10)
connection = TestConnection(connection_test_id=uuid4(), connection_id="example", timeout=10, token="")
try:
    BaseExecutor().queue_workload(connection, session=None)
except NotImplementedError:
    pass
else:
    raise AssertionError("Unadvertised workload type was accepted")

for workload in (low, high, tied, connection):
    executor.queue_workload(workload, session=None)
assert executor.slots_occupied == 4
assert executor.slots_available == -2
assert executor.has_task(high.ti)

connection_key = connection.key
high_key = executor.get_workload_key(high)
tied_key = executor.get_workload_key(tied)
executor.heartbeat()
assert executor.submissions == [connection_key, high_key]
executor.running_state(high_key, info="worker")
assert executor.get_event_buffer(["first"]) == {}
assert executor.get_event_buffer(["second"]) == {high_key: (TaskInstanceState.RUNNING, "worker")}
assert executor.has_task(high.ti)
executor.heartbeat()
assert executor.submissions == [connection_key, high_key]

executor.fail_connection_test(connection_key)
executor.success(high_key)
executor.heartbeat()
assert executor.submissions == [connection_key, high_key, tied_key, executor.get_workload_key(low)]
assert executor.sync_count == 3
assert executor.get_event_buffer() == {high_key: (TaskInstanceState.SUCCESS, None)}
assert executor.get_event_buffer() == {}
assert not executor.has_task(high.ti)

class CoordinateProvider(BaseExecutor):
    def queue_workload(self, workload, session):
        self.success(workload.key, info="finished at submission")

    def try_adopt_task_instances(self, tis):
        completed, accepted, rejected = tis
        self.fail(completed.key, info="finished at adoption")
        return [rejected]

legacy = CoordinateProvider(parallelism=2)
legacy.queue_workload(workload=low, session=None)
assert legacy.get_event_buffer(["first"]) == {low.key: (TaskInstanceState.SUCCESS, "finished at submission")}
assert legacy.try_adopt_task_instances(tis=[low.ti, high.ti, tied.ti]) == [tied.ti]
assert legacy.has_task(high.ti)
assert not legacy.has_task(tied.ti)
assert not legacy.has_task(low.ti)
assert legacy.slots_available == 1
assert legacy.get_event_buffer(["first"]) == {low.key: (TaskInstanceState.FAILED, "finished at adoption")}

print(json.dumps({
    "module": base_executor is sys.modules[path] and BaseExecutor.__module__ == path,
    "class": BaseExecutor is base_executor.BaseExecutor,
    "loader": ExecutorLoader is DefiningExecutorLoader,
    "providers": issubclass(LocalExecutor, BaseExecutor),
}))
"""
    ) == {"module": True, "class": True, "loader": True, "providers": True}


def test_edge_modifier_imports():
    report = _child(
        """
import json
from typing import get_type_hints

from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.providers.common.compat import sdk as provider_sdk
from airflow.sdk import EdgeModifier, Label, definitions
from airflow.sdk.definitions import edges
from airflow.sdk.definitions.edges import EdgeInfoType
from airflow.utils.edgemodifier import Label as legacy_label

print(json.dumps({
    "module": definitions.edges is edges,
    "exports": (
        provider_sdk.EdgeModifier is EdgeModifier is edges.EdgeModifier
        and provider_sdk.Label is legacy_label is Label is edges.Label
    ),
    "factory": type(Label(label="approved")) is EdgeModifier,
    "metadata": get_type_hints(EdgeInfoType) == {"label": str | None},
}))
"""
    )
    assert all(report.values()), report


def test_local_test_bundle(tmp_path, compat_runtime, migrated_db_factory):
    import pickle
    import sqlite3
    from contextlib import closing
    from datetime import timedelta
    from pathlib import Path

    python, _, env = compat_runtime
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        DAG_TEST_NATIVE="True",
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    source = Path(__file__).parent / "probes/dags/bundle_test_probe.py"
    folder = tmp_path / "dags"
    folder.mkdir()
    probe = tmp_path / source.name
    probe.write_bytes(source.read_bytes())
    with closing(sqlite3.connect(database)) as db:
        db.execute("INSERT INTO dag_bundle(name, active) VALUES ('old', 1)")
        db.commit()
        missing = subprocess.run(
            [python, probe],
            env=env,
            cwd=tmp_path,
            capture_output=True,
            text=True,
            timeout=60,
        )
        assert missing.returncode and "ValueError" in missing.stderr, missing.stderr

        (folder / probe.name).write_bytes(source.read_bytes())
        broken = folder / "broken.py"
        broken.write_text(
            'from airflow.sdk import DAG\nraise ValueError("invalid file")\n'
        )

        def parse(date="2026-01-01T09:00:00+09:00", failure=None):
            result = subprocess.run(
                [python, probe],
                env=dict(env, BUNDLE_TEST_DATE=date),
                cwd=tmp_path,
                capture_output=True,
                text=True,
                timeout=60,
            )
            if failure:
                assert result.returncode and failure in result.stderr, result.stderr
            else:
                assert result.returncode == 0, result.stderr

        parse()
        assert db.execute("SELECT filename FROM import_error").fetchall() == [
            ("broken.py",)
        ]
        assert db.execute(
            "SELECT name, active FROM dag_bundle ORDER BY name"
        ).fetchall() == [("dags-folder", 1), ("old", 0)]

        def stored():
            return db.execute(
                """SELECT d.dag_id, v.id, v.version_number, s.id, s.dag_hash,
                          json_extract(s.data, '$.dag.dag_id'),
                          json_extract(s.data, '$.dag.tasks[0].__var.task_id'),
                          c.source_code
                   FROM dag d JOIN dag_version v USING(dag_id)
                   JOIN serialized_dag s ON s.dag_version_id=v.id AND s.dag_id=d.dag_id
                   JOIN dag_code c ON c.dag_version_id=v.id AND c.dag_id=d.dag_id
                   WHERE v.version_number=(SELECT max(version_number) FROM dag_version
                                           WHERE dag_id=d.dag_id)
                   ORDER BY d.dag_id"""
            ).fetchall()

        first = stored()
        assert [(r[0], r[2], *r[5:]) for r in first] == [
            ("bundle_sibling", 1, "bundle_sibling", None, source.read_text()),
            ("bundle_target", 1, "bundle_target", "run", source.read_text()),
        ]

        def instances():
            return db.execute(
                """SELECT t.id, t.task_id, t.state, t.try_number, t.dag_version_id,
                          r.created_dag_version_id, r.state, r.run_type, r.triggered_by,
                          r.logical_date, r.data_interval_start, r.data_interval_end,
                          json_extract(r.conf,'$.message'), r.run_id
                   FROM dag_run r JOIN task_instance t USING(dag_id,run_id)
                   ORDER BY r.id"""
            ).fetchall()

        (original,) = instances()
        assert original[1:] == (
            "run",
            "success",
            1,
            first[1][1],
            first[1][1],
            "success",
            "manual",
            "TEST",
            *["2026-01-01 00:00:00.000000"] * 3,
            "hello",
            "manual__2026-01-02T00:00:00+00:00",
        )
        assert db.execute(
            """SELECT value FROM xcom_v2 WHERE task_instance_id=? AND key='return_value'""",
            (original[0],),
        ).fetchall() == [(42,)]
        broken.write_text("from airflow.sdk import DAG\n")
        db.execute(
            """UPDATE dag SET asset_expression='{}', deadline='[]', is_paused=0
               WHERE dag_id='bundle_target'"""
        )
        db.execute("INSERT INTO dag_tag(name, dag_id) VALUES ('old', 'bundle_target')")
        db.commit()
        parse()
        assert db.execute(
            "SELECT asset_expression, deadline, is_paused FROM dag WHERE dag_id='bundle_target'"
        ).fetchone() == (None, None, 0)
        assert not db.execute(
            "SELECT 1 FROM dag_tag WHERE dag_id='bundle_target'"
        ).fetchall()
        assert stored() == first
        (replacement,) = instances()
        assert replacement[0] != original[0]
        assert replacement[1:] == original[1:]
        parse("none")
        parse("none")
        _, second, third = instances()
        assert second[9:12] == third[9:12] == (None, None, None)
        assert second[-1] != third[-1]
        assert not db.execute("SELECT 1 FROM import_error").fetchall()

        updated = source.read_text().replace("run()", "renamed()")
        (folder / probe.name).write_text(updated)
        before = instances()
        parse(failure="RuntimeError")
        assert instances() == before
        probe.write_text(updated)
        parse()
        sibling, target = stored()
        assert sibling[:-1] == first[0][:-1]
        assert target[2] == 2 and target[1] != first[1][1]
        assert instances()[-1][1:6] == ("renamed", "success", 1, target[1], target[1])
        assert target[4] != first[1][4]
        assert target[6] == "renamed"
        assert sibling[-1] == target[-1] == updated

        broken.write_text(
            'from airflow.sdk import DAG\nother = DAG("other", schedule=None)\n'
        )
        (folder / probe.name).write_text(
            updated
            + "\nfrom functools import partial\ndag.tasks[0].python_callable = partial(int, '42')\n"
        )
        parse()
        assert db.execute(
            """SELECT json_extract(data, '$.dag.tasks[0].__var.python_callable_name')
               FROM serialized_dag WHERE dag_id='bundle_target' ORDER BY last_updated DESC LIMIT 1"""
        ).fetchone() == ("int",)
        broken.write_text(
            'from airflow.sdk import DAG\nraise ValueError("invalid again")\n'
        )
        parse()
        assert db.execute(
            "SELECT has_import_errors, is_stale FROM dag WHERE dag_id='other'"
        ).fetchone() == (1, 1)
        broken.write_text("from airflow.sdk import DAG\n")
        parse()
        assert db.execute(
            "SELECT has_import_errors, is_stale FROM dag WHERE dag_id='other'"
        ).fetchone() == (1, 1)
        assert not db.execute("SELECT 1 FROM import_error").fetchall()
        failing = updated.replace(
            "return 42", 'raise ValueError("task failed")'
        ).replace('state == "success"', 'state == "failed"')
        probe.write_text(failing)
        (folder / probe.name).write_text(failing)
        parse()
        failed = instances()[-1]
        assert failed[2] == failed[6] == "failed"
        assert not db.execute(
            "SELECT 1 FROM xcom_v2 WHERE task_instance_id=?", (failed[0],)
        ).fetchall()
        pipeline = (
            source.read_text()
            .replace(
                "from airflow.sdk import DAG, task",
                """from airflow.sdk import DAG, BaseOperator, task
import pendulum
from datetime import timedelta
from airflow.sdk import Asset, AssetWatcher
from airflow.triggers.base import BaseEventTrigger, TriggerEvent

from airflow.sdk import DeadlineAlert, DeadlineReference, SyncCallback
import attrs
from decimal import Decimal

@attrs.define
class Budget:
    __version__ = 3
    amount: Decimal
    cache: int = attrs.field(init=False, default=0)

alert = DeadlineAlert(DeadlineReference.DAGRUN_LOGICAL_DATE, timedelta(hours=1),
                      SyncCallback("builtins.print", kwargs={"delay": timedelta(seconds=2), "budget": Budget(Decimal("42"))}), name="test")

class Ready(BaseEventTrigger):
    def serialize(self):
        return "reports.Ready", {"policy": {"delay": timedelta(seconds=7), "keys": ("a", "b")}}

    async def run(self):
        yield TriggerEvent("ready")

feed = Asset("feed", watchers=[AssetWatcher("signal", Ready(queue="reports"))])
up = BaseOperator(task_id="inputs.up", retries=2, resources={"cpus": 2},
                  start_date=pendulum.datetime(2025,1,1), inlets=[{"table":"orders"}], outlets=[{"table":"summary"}])
""",
            )
            .replace(
                "    run()",
                """
    @task
    def consume(message, day, timestamp, tomorrow) -> dict:
        from airflow.sdk import get_current_context
        ti = get_current_context()["ti"]
        ti.xcom_push(key="message", value=message)
        assert ti.xcom_pull(key="message") == "hello"
        assert day == "2026-01-01" and tomorrow == "2026-01-02"
        assert timestamp == "2026-01-01T00:00:00+00:00"
        return {"answer": ti.xcom_pull(task_ids="outer.inner.run") + 1}

    from datetime import timedelta
    from airflow.sdk import Label, TaskGroup
    with TaskGroup("outer"), TaskGroup("inner", doc_md="source"):
        producer = run.override(resources={"cpus": 2}, max_retry_delay=timedelta(seconds=2.5))()
    consume = consume.override(executor_config={"feed": feed, "requested": producer.operator.resources, "upstream": up})
    producer >> Label("approved") >> consume("{{ dag_run.conf['message'] }}", "{{ ds }}", "{{ ts }}", "{{ macros.ds_add(ds, 1) }}")
""",
            )
        )
        probe.write_text(pipeline)
        (folder / probe.name).write_text(
            pipeline.replace(
                "run.override(",
                "run.override(executor='LocalExecutor', executor_config={'alert': alert, 'tags': {'a', 'b'}, 'cpu': 2}, ",
            )
        )
        parse()
        [(executor, config)] = db.execute(
            "SELECT executor,executor_config FROM task_instance WHERE task_id='outer.inner.run'"
        ).fetchall()
        assert executor == "LocalExecutor"
        bundled = folder / probe.name
        content = bundled.read_bytes()
        bundled.unlink()
        restored = pickle.loads(config)
        alert = restored.pop("alert")
        assert alert.name == "test" and alert.interval == timedelta(hours=1)
        assert alert.reference.serialize_reference() == {
            "reference_type": "DagRunLogicalDateDeadline"
        }
        assert (
            alert.callback.path == "builtins.print" and alert.callback.executor is None
        )
        budget = alert.callback.kwargs.pop("budget")
        assert budget["__classname__"].endswith(".Budget")
        assert budget["__version__"] == 3
        assert budget["__data__"] == {
            "amount": {
                "__classname__": "decimal.Decimal",
                "__version__": 1,
                "__data__": 42,
            }
        }
        assert alert.callback.kwargs == {
            "delay": {
                "__classname__": "datetime.timedelta",
                "__version__": 2,
                "__data__": 2,
            }
        }
        bundled.write_bytes(content)
        assert restored == {"tags": {"a", "b"}, "cpu": 2}
        [(consumer,)] = db.execute(
            "SELECT executor_config FROM task_instance WHERE task_id='consume'"
        ).fetchall()
        config = pickle.loads(consumer)
        assert config["requested"]["cpus"]["qty"] == 2
        [signal] = config["feed"].watchers
        assert signal.name == "signal"
        assert signal.trigger == {
            "classpath": "reports.Ready",
            "queue": "reports",
            "kwargs": {"policy": {"delay": timedelta(seconds=7), "keys": ("a", "b")}},
        }
        upstream = config["upstream"]
        assert upstream.task_id == "inputs.up" and upstream.task_type == "BaseOperator"
        assert upstream.retries == 2 and upstream.retry_delay == timedelta(minutes=5)
        assert upstream.resources.cpus.qty == 2
        assert upstream.start_date.timestamp() == 1735689600
        assert upstream.inlets == [{"table": "orders"}]
        assert upstream.outlets == [{"table": "summary"}]
        assert db.execute(
            """SELECT x.key, x.value FROM xcom_v2 x
               JOIN task_instance t ON t.id=x.task_instance_id
               WHERE t.task_id='consume' ORDER BY x.key"""
        ).fetchall() == [
            ("answer", 43),
            ("message", '"hello"'),
            ("return_value", '{"answer":43}'),
        ]

        assert db.execute(
            """SELECT json_extract(task.value, '$.__var.max_retry_delay')
               FROM serialized_dag s, json_each(s.data, '$.dag.tasks') task
               WHERE s.id=? AND task.value->>'$.__var.task_id'='outer.inner.run'""",
            (stored()[1][3],),
        ).fetchone() == (2.5,)

        snapshot = json.loads(
            db.execute(
                "SELECT data FROM serialized_dag WHERE id=?", (stored()[1][3],)
            ).fetchone()[0]
        )["dag"]
        assert snapshot["edge_info"] == {
            "outer.inner.downstream_join_id": {"consume": {"label": "approved"}}
        }
        root = snapshot["task_group"]
        kind, outer = root["children"]["outer"]
        assert kind == "taskgroup"
        kind, inner = outer["children"]["outer.inner"]
        assert kind == "taskgroup" and inner["doc_md"] == "source"
        assert inner["children"] == {"outer.inner.run": ["operator", "outer.inner.run"]}

        def metadata(options):
            definition = source.read_text().replace(
                '"bundle_target", schedule=None',
                f'"bundle_target", schedule=None{options}',
            )
            probe.write_text(definition)
            (folder / probe.name).write_text(definition)
            parse()
            assert instances()[-1][2] == instances()[-1][6] == "success"
            return stored()[1]

        links = ', owner_links={"airflow": "https://example.org"}, dag_display_name="Reports"'
        tagged = metadata(', tags=["daily", "ops", "daily"]' + links)
        assert metadata(', tags=["ops", "daily"]' + links)[:-1] == tagged[:-1]
        assert db.execute("SELECT name FROM dag_tag ORDER BY name").fetchall() == [
            ("daily",),
            ("ops",),
        ]
        assert db.execute(
            "SELECT owner, link FROM dag_owner_attributes"
        ).fetchall() == [("airflow", "https://example.org")]
        display = "SELECT dag_display_name FROM dag WHERE dag_id='bundle_target'"
        assert db.execute(display).fetchone() == ("Reports",)
        assert metadata("")[2] == tagged[2] + 1
        assert db.execute(display).fetchone() == (None,)
        assert not db.execute("SELECT 1 FROM dag_tag").fetchall()
        assert not db.execute("SELECT 1 FROM dag_owner_attributes").fetchall()
        assert db.execute(
            """SELECT json_extract(data,'$.dag.tags'), json_extract(data,'$.dag.owner_links.airflow'),
                      json_extract(data,'$.dag.dag_display_name') FROM serialized_dag WHERE id=?""",
            (tagged[3],),
        ).fetchone() == ('["daily","ops"]', "https://example.org", "Reports")
        assert db.execute("PRAGMA foreign_key_check").fetchall() == []


@pytest.mark.parametrize(
    "first_import",
    [
        "airflow.sdk.definitions.dag",
        "airflow.sdk.configuration",
        "airflow.sdk.definitions.xcom_arg",
        "airflow.sdk.definitions.mappedoperator",
        "airflow.sdk.bases.operator",
        "airflow.sdk.definitions.decorators",
    ],
)
def test_standalone_airflow_packages(tmp_path, first_import):
    import importlib.util
    from pathlib import Path

    for name in (
        "riir_airflow",
        "pluggy",
        "wrapt",
        "attrs",
        "attr",
        "pendulum",
        "jinja2",
        "markupsafe",
        "dateutil",
    ):
        package = Path(importlib.util.find_spec(name).origin).parent
        (tmp_path / name).symlink_to(package, target_is_directory=True)
    if (six := importlib.util.find_spec("six")) is not None:
        (tmp_path / "six.py").symlink_to(six.origin)
    (tmp_path / "airflow.cfg").write_text(
        "[core]\nparallelism = 17\n[blue=core]\nparallelism = 19\n"
    )
    probe = Path(__file__).parent / "probes/dags/bundle_test_probe.py"
    (tmp_path / probe.name).write_bytes(probe.read_bytes())
    subprocess.run(
        [
            sys.executable,
            "-IS",
            "-c",
            """
import os
import sys
for key in list(os.environ):
    if key.startswith("AIRFLOW"):
        del os.environ[key]
os.environ["AIRFLOW_HOME"] = sys.argv[1]
sys.path.insert(0, sys.argv[1])
from riir_airflow import _bootstrap
_bootstrap.activate()
from importlib import import_module
first = import_module(sys.argv[2])
from airflow.sdk import importers
from airflow.sdk.importers import python_importer
importer_type = importers.PythonDagImporter
_bootstrap.activate()
assert importers is import_module("airflow.sdk.importers")
assert importers.python_importer is import_module("airflow.sdk.importers.python_importer")
assert importer_type is python_importer.PythonDagImporter is importers.PythonDagImporter
from airflow.sdk import BaseBranchOperator, BranchMixIn, SkipMixin
assert issubclass(BaseBranchOperator, BranchMixIn)
assert issubclass(BranchMixIn, SkipMixin)
for name in (
    "airflow._shared",
    "airflow.sdk._shared",
    "airflow._shared.configuration",
    "airflow.sdk._shared.configuration",
    "airflow.sdk._shared.configuration.exceptions",
):
    try:
        import_module(name)
    except ModuleNotFoundError as error:
        assert name == error.name or name.startswith(error.name + ".")
    else:
        raise AssertionError(name)
import airflow
import airflow.sdk
from airflow.utils.state import TaskInstanceState

assert airflow.__version__ == "3.4.0"
assert airflow.sdk.__version__ == "1.4.0"
from airflow.sdk import TaskGroup, DAG
from airflow.sdk.definitions.taskgroup import TaskGroup as Group
from airflow.sdk.definitions.dag import DAG as Dag
assert TaskGroup is Group and DAG is Dag
import datetime
from jinja2.sandbox import SandboxedEnvironment
from jinja2.nativetypes import NativeEnvironment
templated = DAG("templated", schedule=None, render_template_as_native_obj=True,
                user_defined_macros={"n": 21}, user_defined_filters={"double": lambda n: n * 2})
env = templated.get_template_env()
assert isinstance(env, NativeEnvironment)
assert env.from_string("{{ n | double }}").render() == 42
sandbox = templated.get_template_env(force_sandboxed=True)
assert isinstance(sandbox, SandboxedEnvironment)
assert sandbox.from_string("{{ day | ds_nodash }}").render(day=datetime.date(2026, 1, 2)) == "20260102"
from airflow.sdk import BaseOperator
from airflow.sdk.bases import operator
from airflow.sdk.definitions.mappedoperator import MappedOperator
assert BaseOperator is operator.BaseOperator
from airflow.sdk import ResumableJobMixin

class ExternalJob(ResumableJobMixin, BaseOperator):
    def submit_job(self, context):
        context["submitted"].append("remote-1")
        return context["submitted"][-1]

    def get_job_status(self, external_id, context):
        return context["status"]

    def is_job_active(self, status):
        return status == "active"

    def is_job_succeeded(self, status):
        return status == "done"

    def poll_until_complete(self, external_id, context):
        return "polling"

    def get_job_result(self, external_id, context):
        return external_id

class JobStore(dict):
    set = dict.__setitem__

job = ExternalJob(task_id="external")
state = JobStore()
ctx = dict(task_state_store=state, submitted=[])
assert job.execute_resumable(ctx) == "remote-1"
assert state == {"remote_job_id": "remote-1"}
ctx["status"] = "active"
assert job.execute_resumable(ctx) == "polling"
ctx["status"] = "done"
assert job.execute_resumable(ctx) == "remote-1"
assert ctx["submitted"] == ["remote-1"]


class RenderTask(BaseOperator):
    template_fields = ("message",)
    def __init__(self, *, message, **kwargs):
        super().__init__(**kwargs)
        self.message = message

    def execute(self, context):
        return self.message

with templated:
    start = BaseOperator(task_id="start")
    with TaskGroup("group"):
        end = RenderTask(task_id="end", message="{{ n | double }}")
    start >> end
assert isinstance(end, BaseOperator) and templated.get_task("group.end") is end
assert end.label == "end" and end.upstream_list == [start]
assert start.downstream_list == [end] and not start.upstream_task_ids
assert not end.is_mapped and not end.get_needs_expansion()
end.render_template_fields({})
assert end.execute(context={}) == 42
from airflow.sdk import Param, ParamsDict
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.sdk.definitions import param
from airflow.sdk.exceptions import ParamValidationError
assert Param is param.Param and ParamsDict is param.ParamsDict
count = Param(1, type="integer")
params = ParamsDict({"count": count, "empty": None})
assert params.get_param("count") is count
assert params.validate() == {"count": 1, "empty": None}
params.update({"count": 2})
try:
    params["count"] = "invalid"
except ParamValidationError:
    pass
else:
    raise AssertionError("invalid update accepted")
assert params["count"] == count.resolve() == 2
dag = DAG("parameters", schedule=BaseTimetable(), params={"count": count})
assert type(dag.params) is ParamsDict and dag.params["count"] == 2
assert dag.param("fallback", 3).resolve({}) == 3
with dag as entered:
    assert entered is dag
    from airflow.sdk import XComArg
    from airflow.sdk.definitions import xcom_arg, edges
    from airflow.sdk.types import NOTSET, ArgNotSet
    assert XComArg is xcom_arg.XComArg
    assert Param().value is NOTSET is xcom_arg.NOTSET
    assert isinstance(NOTSET, ArgNotSet)
    assert isinstance(dag.param("count"), xcom_arg.ResolveMixin)
    assert isinstance(edges.EdgeModifier(), xcom_arg.DependencyMixin)
    left, center, right = (TaskGroup(name) for name in ("left", "center", "right"))
    assert isinstance(center, xcom_arg.DependencyMixin)
    output = XComArg(center)
    assert output.zip(output).fillvalue is NOTSET
    assert output.zip(output, fillvalue=None).fillvalue is None
    assert list(XComArg.iter_xcom_references({"nested": [1, output["key"]]})) == [(center, "key")]
    assert ([left] >> output) is output
    assert (output >> right) is right
    assert center.upstream_group_ids == {"left"}
    assert center.downstream_group_ids == {"right"}
    try:
        with DAG("inner", schedule=BaseTimetable()) as inner:
            assert TaskGroup("inside").dag is inner
            raise LookupError
    except LookupError:
        pass
    with TaskGroup("outer") as outer:
        assert outer.dag is dag and outer.parent_group == dag.task_group
        try:
            with TaskGroup("nested") as nested:
                assert nested.parent_group == outer
                raise LookupError
        except LookupError:
            pass
        assert TaskGroup("restored").parent_group == outer
    assert TaskGroup("sibling").parent_group == dag.task_group
    class Task:
        node_id = task_id = "sample"
        start_date = end_date = task_group = None
        trigger_rule = "all_success"
    with TaskGroup("tasks") as tasks:
        task = Task()
        dag.add_task(task)
        assert task.dag is dag and task.task_group == tasks
        assert dag.task_dict["tasks.sample"] is task
from pathlib import Path
from types import SimpleNamespace
root = Path(sys.argv[1])
source = root / "auto-register.py"
source.write_text('''from airflow.sdk import DAG
from airflow.sdk.bases.timetable import BaseTimetable
with DAG("registered", schedule=BaseTimetable()): pass
with DAG("ignored", schedule=BaseTimetable(), auto_register=False): pass
''')
os.environ["AIRFLOW__CORE__DAGBAG_IMPORT_TIMEOUT"] = "0"
importer = importers.PythonDagImporter()
definition = importers.FilesystemDagDefinition(source)
bundle = SimpleNamespace(path=root, name="test")
scan = root / "scan"
nested = scan / "nested"
nested.mkdir(parents=True)
candidate = nested / "keep.py"
candidate.write_bytes(b"# AirFlow ASSET")
(nested / "skip.py").write_bytes(b"# airflow DAG")
(scan / "helper.py").write_bytes(b"# dag")
(scan / ".airflowignore").write_text("nested/*.py # ignored")
(nested / ".airflowignore").write_text("!keep.py")
def discovered(path, safe=True):
    items = importer.list_dag_definitions(SimpleNamespace(path=path), safe_mode=safe)
    return {item.path.relative_to(scan).as_posix() for item in items}
assert discovered(candidate) == {"nested/keep.py"}
assert discovered(scan) == {"nested/keep.py"}
assert discovered(scan, False) == {"nested/keep.py", "helper.py"}
os.environ["AIRFLOW__CORE__DAG_IGNORE_FILE_SYNTAX"] = "regexp"
(scan / ".airflowignore").write_text("^nested/keep[.]py$")
(nested / ".airflowignore").write_text("[")
assert discovered(scan) == {"nested/skip.py"}
del os.environ["AIRFLOW__CORE__DAG_IGNORE_FILE_SYNTAX"]
(nested / ".airflowignore").unlink()
def legacy(*, file_path, zip_file):
    return file_path == str(scan / "helper.py") and zip_file is None
def modern(*, file_path, zip_file):
    return file_path.path == candidate and zip_file is None
modern.accepts_dag_definition = True
key = "AIRFLOW__CORE__MIGHT_CONTAIN_DAG_CALLABLE"
os.environ[key] = "__main__.legacy"
assert discovered(scan) == {"helper.py"}
os.environ[key] = "__main__.modern"
assert discovered(scan) == {"nested/keep.py"}
del os.environ[key]
valid = source.read_text()
source.write_text(valid.replace("registered", "discarded") + "raise ValueError()")
failed = importer.import_definition(definition, bundle)
assert not failed.success and not failed.dags
source.write_text(valid)
result = importer.import_definition(definition, bundle)
del os.environ["AIRFLOW__CORE__DAGBAG_IMPORT_TIMEOUT"]
assert result.success, result.errors
registered, = result.dags
assert type(registered) is DAG and registered.dag_id == "registered"
assert dag.param("count").resolve({"params": {"count": 4}}) == 4
try:
    DAG("required", schedule=BaseTimetable(), params={"missing": Param()})
except ValueError as error:
    assert isinstance(error.__cause__, ParamValidationError)
else:
    raise AssertionError("required parameter accepted without a default")
class Workflow:
    dag_id = "workflow"
dag = Workflow()
root = dag.task_group = TaskGroup.create_root(dag=dag)
def group(name):
    return TaskGroup(name, dag=dag, parent_group=root)
end, middle, start = map(group, ["end", "middle", "start"])
assert (start >> middle) is middle
assert ([middle] >> end) is end
assert end.upstream_group_ids == {"middle"}
assert middle.downstream_group_ids == {"end"}
assert middle.upstream_group_ids == {"start"}
assert start.downstream_group_ids == {"middle"}
assert start.get_dag() is dag and start.has_dag() and start.dag_id == "workflow"
assert not start.get_flat_relative_ids()
assert not end.get_direct_relatives(upstream=True)
assert root.topological_sort() == [start, middle, end]
try:
    group("invalid.id")
except ValueError:
    pass
else:
    raise AssertionError
from airflow.sdk import conf
from airflow.sdk import configuration as sdk
assert sdk.conf is conf
assert first is import_module(sys.argv[2])
if sys.argv[2] == "airflow.sdk.configuration":
    assert first.conf is conf
elif sys.argv[2] == "airflow.sdk.definitions.xcom_arg":
    assert first.XComArg is XComArg
elif sys.argv[2] == "airflow.sdk.bases.operator":
    assert first.BaseOperator is BaseOperator
elif sys.argv[2] == "airflow.sdk.definitions.mappedoperator":
    assert first.MappedOperator is MappedOperator
elif sys.argv[2] == "airflow.sdk.definitions.decorators":
    from airflow.sdk.definitions.context import get_current_context
    assert airflow.sdk.get_current_context is get_current_context
    for name in ("task", "task_group", "result", "setup", "teardown"):
        assert getattr(first, name) is getattr(airflow.sdk, name)
else:
    assert first.DAG is DAG
assert conf.get("core", "dags_folder") == os.path.join(sys.argv[1], "dags")
assert conf.getint("core", "parallelism") == 17
assert conf.getint("core", "parallelism", team_name="blue") == 19
os.environ["AIRFLOW__BLUE___CORE__PARALLELISM"] = "23"
assert conf.getint("core", "parallelism", team_name="blue") == 23
assert conf.is_sensitive_option("core", "fernet_key")
assert sdk.ensure_secrets_loaded([]) == []
other = sdk.AirflowSDKConfigParser()
other.validate()
other.set("core", "parallelism", "42")
assert other.getint("core", "parallelism") == 42
assert conf.getint("core", "parallelism") == 17
other.remove_all_read_configurations()
assert other.get("core", "dags_folder") == os.path.join(sys.argv[1], "dags")
assert other.get("custom", "missing", fallback="ok") == "ok"
try:
    other.get("custom", "missing")
except sdk.AirflowConfigException:
    pass
else:
    raise AssertionError("missing option accepted")
assert TaskInstanceState.SUCCESS == "success"
from airflow.sdk import setup, teardown
with DAG("lifecycle", schedule=None) as lifecycle:
    @setup
    def prepare():
        return 42

    @teardown(on_failure_fail_dagrun=True)
    def cleanup(value):
        pass

    cleanup(prepare())
assert lifecycle.get_task("prepare").is_setup
end = lifecycle.get_task("cleanup")
assert end.is_teardown and end.on_failure_fail_dagrun
assert end.trigger_rule == "all_done_setup_success"
assert end.upstream_task_ids == {"prepare"}
os.environ["DAG_TEST_NATIVE"] = "True"
os.environ["AIRFLOW__CORE__DAGBAG_IMPORT_TIMEOUT"] = "0"
probe = importers.FilesystemDagDefinition(bundle.path / "bundle_test_probe.py")
parsed = importer.import_definition(probe, bundle)
assert parsed.success, parsed.errors
dags = {d.dag_id: d for d in parsed.dags}
assert set(dags) == {"bundle_target", "bundle_sibling"}
target = dags["bundle_target"]
target.validate()
assert set(target.task_ids) == {"run"}
assert target.get_task("run").python_callable() == 42
""",
            str(tmp_path),
            first_import,
        ],
        check=True,
        timeout=30,
    )


def test_local_executor_worker(tmp_path, compat_runtime, migrated_db_factory):
    import sqlite3
    from contextlib import closing
    from pathlib import Path

    from cryptography.fernet import Fernet

    key = Fernet.generate_key()
    python, _, env = compat_runtime
    env = dict(
        env,
        AIRFLOW__CORE__FERNET_KEY=key.decode(),
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__CORE__EXECUTOR="LocalExecutor",
        DAG_TEST_NATIVE="True",
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    source = Path(__file__).parent / "probes/dags/bundle_test_probe.py"
    folder = tmp_path / "dags"
    folder.mkdir()
    probe = tmp_path / source.name
    script = source.read_text().replace(
        "dag.test(**options)", "dag.test(use_executor=True, **options)"
    )
    with closing(sqlite3.connect(database)) as db:
        db.execute(
            "INSERT INTO variable(key, val, is_encrypted) VALUES ('service', '42', 0)"
        )
        db.commit()
        for body, state in [
            (
                """from airflow.sdk import BaseHook, BaseNotifier, BranchMixIn, SkipMixin
        from airflow.sdk.lineage import HookLineageCollector
        assert issubclass(BranchMixIn, SkipMixin)
        assert BaseHook(logger_name="probe").log.name == "airflow.task.hooks.probe"
        HookLineageCollector().log.info("collecting")
        class Report(BaseNotifier):
            def notify(self, context):
                self.log.info("reporting")
                context["pid"] = os.getpid()
        context = {}
        Report()(context)
        return context["pid"]""",
                "success",
            ),
            (
                """from airflow.sdk import BaseNotifier
        class Broken(BaseNotifier):
            def notify(self, context):
                raise ValueError("delivery failed")
        Broken()({})""",
                "failed",
            ),
            (
                """from datetime import UTC, datetime
        from airflow.sdk import get_current_context
        run = get_current_context()["dag_run"]
        assert isinstance(run.logical_date, datetime) and run.logical_date.tzinfo is UTC
        assert run.run_after == run.logical_date
        return os.getpid()""",
                "success",
            ),
            (
                """from airflow.sdk import Variable
        from airflow.sdk.exceptions import AirflowRuntimeError, ErrorType
        assert Variable.get("service", deserialize_json=True) == 42
        Variable.set("service", {"count": 3}, description="probe", serialize_json=True)
        assert Variable.get("service", deserialize_json=True) == {"count": 3}
        Variable.set("new_service", "created")
        os.environ["AIRFLOW_VAR_SERVICE"] = "override"
        assert Variable.get("service") == "override"
        assert Variable.get("missing", default=None) is None
        try:
            Variable.get("missing")
        except AirflowRuntimeError as error:
            assert error.error.error == ErrorType.VARIABLE_NOT_FOUND
        else:
            raise AssertionError("missing variable accepted")
        return os.getpid()""",
                "success",
            ),
            (
                """from airflow.sdk import Variable
        assert Variable.get("new_service") == "created"
        return os.getpid()""",
                "success",
            ),
            (
                'from airflow.sdk import Variable; return Variable.get("missing")',
                "failed",
            ),
            ('raise ValueError("task failed")', "failed"),
            ("os._exit(0)", "failed"),
        ]:
            code = script.replace("return 42", body).replace(
                'state == "success"', f'state == "{state}"'
            )
            probe.write_text(code)
            (folder / probe.name).write_text(code)
            with subprocess.Popen([python, probe], env=env, cwd=tmp_path) as parent:
                assert parent.wait(timeout=60) == 0
            task, run, pid, value = db.execute("""
                SELECT t.state, r.state, t.pid, x.value
                FROM task_instance t JOIN dag_run r USING(dag_id, run_id)
                LEFT JOIN xcom_v2 x ON x.task_instance_id=t.id AND x.key='return_value'
                ORDER BY r.id DESC LIMIT 1""").fetchone()
            assert task == run == state
            assert pid and pid != parent.pid
            assert value == (pid if state == "success" else None)
        value, encrypted, description = db.execute(
            "SELECT val, is_encrypted, description FROM variable WHERE key='service'"
        ).fetchone()
        assert encrypted and description == "probe"
        assert Fernet(key).decrypt(value.encode()) == b'{\n  "count": 3\n}'
        code = script.replace(
            "    run()",
            """    from airflow.sdk import BaseBranchOperator

    class Pick(BaseBranchOperator):
        def choose_branch(self, context):
            return "run"

    @task
    def excluded():
        raise AssertionError("excluded task ran")

    branch = Pick(task_id="pick")
    branch >> run()
    branch >> excluded()

    from airflow.sdk import BaseOperator
    class Queued(BaseOperator):
        def execute(self, context):
            raise AssertionError("queued task ran")
    branch >> Queued(task_id="waiting", trigger_rule="always")""",
        )
        probe.write_text(code)
        (folder / probe.name).write_text(code)
        subprocess.run([python, probe], env=env, cwd=tmp_path, check=True, timeout=60)
        assert db.execute("""
            SELECT t.task_id, t.state, x.value
            FROM task_instance t JOIN dag_run r USING(dag_id, run_id)
            LEFT JOIN xcom_v2 x ON x.task_instance_id=t.id AND x.key='skipmixin_key'
            WHERE r.id=(SELECT max(id) FROM dag_run) ORDER BY t.task_id
        """).fetchall() == [
            ("excluded", "skipped", None),
            ("pick", "success", '{"followed":["run"]}'),
            ("run", "success", None),
            ("waiting", "skipped", None),
        ]
        assert not db.execute("PRAGMA foreign_key_check").fetchall()


@pytest.mark.differential
@pytest.mark.parametrize("mode", ["airflow", "riir", "wheel"])
def test_sdk_secret_task(tmp_path, compat_runtime, migrated_db_factory, mode):
    import os
    import sqlite3
    from contextlib import closing, nullcontext
    from pathlib import Path

    from cryptography.fernet import Fernet

    from .probes.support import execution_api

    key = Fernet.generate_key()

    python, _, env = compat_runtime
    if mode != "wheel":
        python = sys.executable
        env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    folder = tmp_path / "dags"
    folder.mkdir()
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__FERNET_KEY=key.decode(),
        AIRFLOW_CONN_PROBE_URI="http://demo:sample123@example.invalid:8080/path",
        AIRFLOW_CONN_PROBE_JSON='{"conn_type":"http","host":"json.invalid","port":"4040"}',
        AIRFLOW__CORE__DAGS_FOLDER=str(folder),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__CORE__EXECUTOR="LocalExecutor",
        AIRFLOW__CORE__PARALLELISM="1",
        AIRFLOW__API_AUTH__JWT_SECRET="synthetic-secret-probe-" * 3,
        DAG_TEST_NATIVE=str(mode != "airflow"),
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    with closing(sqlite3.connect(database)) as db, db:
        db.execute(
            """INSERT INTO connection(conn_id,conn_type,host,password,extra,is_encrypted,is_extra_encrypted)
               VALUES ('probe_db','http','db.invalid',?,?,1,1)""",
            (
                Fernet(key).encrypt(b"db-secret").decode(),
                Fernet(key).encrypt(b'{"region":"west"}').decode(),
            ),
        )
    source = Path(__file__).parent / "probes/dags/bundle_test_probe.py"
    probe = folder / source.name
    script = source.read_text().replace(
        "dag.test(**options)", "dag.test(use_executor=True, **options)"
    )
    probe.write_text(
        script.replace(
            "return 42",
            """from airflow.sdk.log import mask_secret, redact
        from enum import Enum
        token = "synthetic.+[360]"
        assert redact(token) == token
        assert mask_secret(token) is None
        assert redact(Enum("Credential", {"TOKEN": token}).TOKEN) == "***"
        assert redact(f"prefix {token}/{token}") == "prefix ***/***"
        mask_secret({"apiToken": ["demo-value"], "label": "visible"})
        mask_secret("tiny")
        assert redact(["demo-value", "visible", "tiny"]) == ["***", "visible", "tiny"]
        assert redact({"privateKey": ["sample", 1]}, replacement="X") == {"privateKey": ["X", 1]}
        from airflow.sdk import Connection
        from airflow.sdk.exceptions import AirflowNotFoundException
        uri = Connection.get("probe_uri")
        assert uri.login == "demo" and uri.password == "sample123"
        assert redact(uri.password) == "***"
        cfg = Connection.get("probe_json")
        stored = Connection.get("probe_db")
        assert stored.password == "db-secret" and stored.extra_dejson == {"region": "west"}
        try:
            Connection.get("probe_missing")
        except AirflowNotFoundException:
            return [os.getpid(), uri.host, uri.port, cfg.host, cfg.port, stored.host]
        raise AssertionError("missing connection resolved")""",
        )
    )
    if mode == "wheel":
        (tmp_path / source.name).write_bytes(probe.read_bytes())
        probe = tmp_path / source.name
    with (
        nullcontext() if mode == "wheel" else execution_api(tmp_path, env),
        subprocess.Popen([python, probe], env=env, cwd=tmp_path) as parent,
    ):
        assert parent.wait(timeout=90) == 0
    with closing(sqlite3.connect(database)) as db:
        task, run, pid, value = db.execute("""
            SELECT t.state, r.state, t.pid, x.value
            FROM task_instance t JOIN dag_run r USING(dag_id, run_id)
            JOIN xcom_v2 x ON x.task_instance_id=t.id AND x.key='return_value'
        """).fetchone()
    assert task == run == "success"
    assert pid and pid != parent.pid
    assert json.loads(value) == [
        pid,
        "example.invalid",
        8080,
        "json.invalid",
        4040,
        "db.invalid",
    ]


def test_sdk_redact_shared_values(compat_runtime):
    python, _, env = compat_runtime
    subprocess.run(
        [
            python,
            "-c",
            """
from riir_airflow import _bootstrap
_bootstrap.activate()
from airflow.sdk.log import mask_secret, redact

cycle = []
cycle.extend([cycle, cycle])
assert redact(cycle) == ["<redaction-failed>"] * 2
mask_secret("example360")
shared = ["example360", "visible"]
assert redact({"password": shared, "label": shared}) == {
    "password": ["***", "***"], "label": ["***", "visible"]
}
for _ in range(40):
    shared = [shared, shared]
result = redact(shared, max_depth=1)
for _ in range(40):
    result = result[0]
assert result == ["***", "visible"]
""",
        ],
        env=env,
        check=True,
        timeout=30,
    )


@pytest.mark.parametrize("custom", [False, True])
def test_local_test_initializes_sqlite(
    tmp_path, compat_runtime, migrated_db_factory, custom
):
    import sqlite3
    from contextlib import closing
    from pathlib import Path

    python, _, env = compat_runtime
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        DAG_TEST_NATIVE="True",
    )
    if custom:
        env.update(
            AIRFLOW__CORE__DEFAULT_POOL_TASK_SLOT_COUNT="7",
            AIRFLOW__LOGGING__LOG_FILENAME_TEMPLATE="custom.log",
        )
    reference = migrated_db_factory.template_for(env)
    source = Path(__file__).parent / "probes/dags/bundle_test_probe.py"
    probe = tmp_path / source.name
    probe.write_bytes(source.read_bytes())
    folder = tmp_path / "dags"
    folder.mkdir()
    (folder / probe.name).write_bytes(probe.read_bytes())
    database = tmp_path / "airflow.db"
    if custom:
        database.touch()
    result = subprocess.run(
        [python, probe],
        env=env,
        cwd=tmp_path,
        capture_output=True,
        text=True,
        timeout=60,
    )
    assert result.returncode == 0, result.stderr

    def schema(connection):
        return [
            (kind, name, table, " ".join(sql.split()) if sql else None)
            for kind, name, table, sql in connection.execute(
                "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name"
            )
        ]

    with (
        closing(sqlite3.connect(database)) as db,
        closing(sqlite3.connect(reference)) as stock,
    ):
        assert schema(db) == schema(stock)
        for query in (
            "SELECT * FROM alembic_version",
            "SELECT * FROM slot_pool",
            "SELECT id, filename, elasticsearch_id FROM log_template ORDER BY id",
        ):
            assert db.execute(query).fetchall() == stock.execute(query).fetchall()
        assert db.execute("SELECT state FROM dag_run").fetchall() == [("success",)]
        assert db.execute(
            "SELECT value FROM xcom_v2 WHERE key='return_value'"
        ).fetchall() == [(42,)]
        assert db.execute("PRAGMA foreign_key_check").fetchall() == []


def test_deadline_registration_without_core_model(tmp_path, isolated_airflow):
    isolated_airflow("models/deadline.py")
    report = _child(
        """
import json
import pytest
from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.sdk import BaseDeadlineReference, DeadlineReference, deadline_reference

class Cutoff:
    pass

with pytest.raises(ValueError):
    deadline_reference(Cutoff)

@deadline_reference
class Cutoff(BaseDeadlineReference):
    pass

print(json.dumps(DeadlineReference.Cutoff.serialize_reference()))
""",
        cwd=tmp_path,
    )
    assert report == {"reference_type": "Cutoff"}


@pytest.mark.differential
@pytest.mark.parametrize("mode", ["airflow", "compat"])
def test_configured_local_bundles(tmp_path, compat_runtime, migrated_db_factory, mode):
    import os
    import sqlite3
    from contextlib import closing
    from pathlib import Path

    if mode == "compat":
        python, _, env = compat_runtime
    else:
        python = sys.executable
        env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__CORE__EXECUTOR="LocalExecutor",
        AIRFLOW__CORE__MIN_SERIALIZED_DAG_UPDATE_INTERVAL="0",
        DAG_TEST_NATIVE=str(mode == "compat"),
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    bundles = []
    for name in ("empty", "selected", "later"):
        root = tmp_path / name
        root.mkdir()
        bundles.append(
            {
                "name": name,
                "classpath": "airflow.dag_processing.bundles.local.LocalDagBundle",
                "kwargs": {"path": str(root)},
            }
        )
    source = Path(__file__).parent / "probes/dags/bundle_test_probe.py"
    probe = tmp_path / source.name
    probe.write_text(
        source.read_text().replace(
            "dag.test(**options)",
            f"dag.test(use_executor={mode == 'compat'}, **options)",
        )
    )
    selected = tmp_path / "selected/nested/manual.py"
    selected.parent.mkdir()
    selected.write_bytes(source.read_bytes())
    (tmp_path / "selected/broken.py").write_text(
        'from airflow.sdk import DAG\nraise ValueError("broken")\n'
    )
    (tmp_path / "later/manual.py").write_text(
        'from airflow.sdk import DAG\nfrom pathlib import Path\nPath("visited").touch()\n'
    )
    with closing(sqlite3.connect(database)) as db:
        for step, name in enumerate(("selected", "renamed", "renamed")):
            if step == 1:
                bundles[1]["name"] = name
                bundles[0], bundles[1] = bundles[1], bundles[0]
            elif step == 2:
                # Once recorded, the owner takes precedence over discovery order.
                bundles.reverse()
            env["AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_CONFIG_LIST"] = json.dumps(bundles)
            subprocess.run(
                [python, probe], env=env, cwd=tmp_path, check=True, timeout=90
            )
            assert not (tmp_path / "visited").exists()
            assert db.execute(
                "SELECT bundle_name, filename FROM import_error"
            ).fetchall() == [(name, "broken.py")]
            assert (
                db.execute(
                    "SELECT bundle_name, relative_fileloc FROM dag ORDER BY dag_id"
                ).fetchall()
                == [(name, "nested/manual.py")] * 2
            )
        assert db.execute(
            "SELECT name, active FROM dag_bundle ORDER BY name"
        ).fetchall() == [("empty", 1), ("later", 1), ("renamed", 1), ("selected", 0)]
        assert db.execute(
            """SELECT v.dag_id, v.version_number, v.bundle_name,
                      json_extract(s.data, '$.__version'),
                      json_extract(s.data, '$.dag.bundle_name'), c.source_code
               FROM dag_version v JOIN serialized_dag s ON s.dag_version_id=v.id
               JOIN dag_code c ON c.dag_version_id=v.id
               ORDER BY v.dag_id, v.version_number"""
        ).fetchall() == [
            (dag, version, name, 3, name, source.read_text())
            for dag, version, name in [
                ("bundle_sibling", 1, "renamed"),
                ("bundle_target", 1, "selected"),
                ("bundle_target", 2, "renamed"),
            ]
        ]

        # Drive rescans from a healthy file while the original file fails and recovers.
        driver = source.read_text().replace("bundle_", "driver_")
        (selected.parent / "driver.py").write_text(driver)
        probe.write_text(probe.read_text().replace("bundle_", "driver_"))

        def history():
            return db.execute(
                """SELECT v.id, s.id, s.data, r.run_id, r.state, t.id, t.state
                   FROM dag_version v JOIN serialized_dag s ON s.dag_version_id=v.id
                   JOIN dag_run r ON r.created_dag_version_id=v.id
                   JOIN task_instance t ON t.dag_version_id=v.id AND t.run_id=r.run_id
                   WHERE v.dag_id='bundle_target' ORDER BY r.id"""
            ).fetchall()

        original = history()
        assert original

        def rescan(content, sibling, target):
            selected.write_text(content)
            subprocess.run(
                [python, probe], env=env, cwd=tmp_path, check=True, timeout=90
            )
            assert db.execute(
                "SELECT dag_id, is_stale, has_import_errors FROM dag ORDER BY dag_id"
            ).fetchall() == [
                ("bundle_sibling", sibling, sibling),
                ("bundle_target", target, target),
                ("driver_sibling", 0, 0),
                ("driver_target", 0, 0),
            ]
            assert history() == original

        rescan('from airflow.sdk import DAG\nraise ValueError("broken")\n', 1, 1)
        rescan(
            'from airflow.sdk import DAG\nsibling = DAG("bundle_sibling", schedule=None)\n',
            0,
            1,
        )
        rescan(source.read_text(), 0, 0)


@pytest.mark.differential
@pytest.mark.parametrize("interval", [False, True])
@pytest.mark.parametrize("single", [False, True])
def test_scheduled_bundle(
    tmp_path, compat_runtime, migrated_db_factory, interval, single
):
    import os
    import sqlite3
    from contextlib import closing
    from pathlib import Path

    folder = tmp_path / "dags"
    folder.mkdir()
    probe = folder / "scheduled.py"
    source = (Path(__file__).parent / "probes/dags/bundle_test_probe.py").read_text()
    probe.write_text(
        source[: source.index("from airflow.sdk import")]
        + """
from datetime import timedelta
from dateutil.relativedelta import relativedelta
import pendulum
from airflow.sdk import Asset, DAG, BaseOperator, TaskGroup
from airflow.sdk import ExceptionRetryPolicy, RetryAction, RetryRule

a = Asset(name="orders", uri="s3://bucket/orders", extra={"key": 1})
monthly = DAG("monthly", schedule=relativedelta(months=1), catchup=True,
              start_date=pendulum.datetime(2024, 1, 31))
"""
        + (
            """dag = monthly
"""
            if single
            else """
if os.environ["AIRFLOW__SCHEDULER__CREATE_CRON_DATA_INTERVALS"] == "True":
    rolling = DAG("rolling", schedule=relativedelta(months=1), catchup=False,
                  start_date=pendulum.datetime(2024, 1, 31))
assets = DAG("assets", schedule=[a, Asset("b") | Asset("c")])
direct = DAG("direct", schedule=a)
import airflow.sdk as sdk
from airflow.triggers.base import BaseEventTrigger, TriggerEvent

class WatchTrigger(BaseEventTrigger):
    def serialize(self):
        return "__main__.WatchTrigger", {"poll": 3}

    async def run(self):
        yield TriggerEvent("ready")

alias = sdk.AssetAlias("feed")
watched = Asset("watched", watchers=[sdk.AssetWatcher("signal", WatchTrigger())])
by_name = Asset.ref(name="orders")
by_uri = Asset.ref(uri="s3://bucket/orders")
lookup = DAG("lookup", is_paused_upon_creation=False, schedule=(alias | by_name) & (by_uri | watched))
rollup = sdk.RollupMapper(upstream_mapper=sdk.StartOfDayMapper(), window=sdk.DayWindow())
partitioned = DAG("partitioned", schedule=sdk.PartitionedAssetTimetable(
    a & by_name, partition_mapper_config={a: rollup}))
runtime_keys = DAG("runtime_keys", schedule=sdk.PartitionedAtRuntime())
if os.environ["DAG_TEST_NATIVE"] == "True":
    # Stock 3.4.0 omits _summary when encoding SDK events but requires it on read.
    events = DAG("events", schedule=sdk.EventsTimetable([pendulum.datetime(2030, 3, 1), pendulum.datetime(2030, 2, 1)]))
    midnight = DAG("midnight", schedule=relativedelta(months=1, hour=0),
                   start_date=pendulum.datetime(2024, 1, 31, 12), catchup=True)
with DAG("lineage", schedule=None) as lineage:
    BaseOperator(task_id="publish", outlets=[alias], inlets=[by_name])


with DAG("grouped", schedule=None) as grouped:
    start = BaseOperator(task_id="start")
    with TaskGroup("outer", tooltip="group") as outer:
        with TaskGroup("inner") as inner:
            BaseOperator(task_id="left")
            BaseOperator(task_id="right")
        inner >> BaseOperator(task_id="join")
    with TaskGroup("last", prefix_group_id=False) as last:
        BaseOperator(task_id="end")
    start >> outer >> last

dates = dict(start_date=pendulum.datetime(2024, 1, 1, 9, 15, tz="Asia/Seoul"),
             end_date=pendulum.datetime(2025, 1, 1), catchup=True)
scheduled = DAG("scheduled", schedule="@daily", **dates)
mixed = DAG("mixed", schedule=relativedelta(months=1, days=2, hours=3), **dates)
cron = sdk.CronTriggerTimetable("0 3 * * *", timezone="UTC")
either = DAG("either", schedule=sdk.AssetOrTimeSchedule(assets=a, timetable=cron), **dates)
both = DAG("both", schedule=sdk.AssetAndTimeSchedule(assets=a, timetable=cron), **dates)
keyed = DAG("keyed", schedule=sdk.CronPartitionTimetable("0 3 * * *", timezone="UTC", run_offset=-1), **dates)
multi = DAG("multi", schedule=sdk.MultipleCronTriggerTimetable("0 3 * * *", "0 7 * * *", timezone="UTC"), **dates)
dag = assets if os.environ["AIRFLOW__SCHEDULER__CREATE_CRON_DATA_INTERVALS"] == "True" else scheduled
with DAG("delta", schedule=timedelta(hours=2), **dates) as sibling:
    policy = ExceptionRetryPolicy(rules=[RetryRule(
        exception="builtins.RuntimeError", action=RetryAction.RETRY,
        retry_delay=timedelta(seconds=120),
    )])
    BaseOperator(task_id="first", retries=1, retry_policy=policy) >> BaseOperator(task_id="second")
once = DAG("once", schedule="@once", **dates)
fixed = DAG("fixed", schedule="@daily", catchup=True,
            start_date=pendulum.datetime(2024, 1, 1, 10, tz=pendulum.fixed_timezone(19800)))
random_tick = DAG("random_tick", schedule="R 0 * * *", **dates)
expired = DAG("expired", schedule="0 0 1 1 * 0 2024", catchup=False)
"""
        )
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
            AIRFLOW__CORE__DAGS_FOLDER=str(folder),
            AIRFLOW__CORE__EXECUTOR="LocalExecutor",
            AIRFLOW__CORE__LOAD_EXAMPLES="False",
            AIRFLOW__SCHEDULER__CREATE_CRON_DATA_INTERVALS=str(interval),
            DAG_TEST_NATIVE=str(native),
            BUNDLE_TEST_DATE="2024-03-02T12:34:00+00:00",
        )
        database = migrated_db_factory.prepare(home, env)
        subprocess.run([python, probe], env=env, cwd=home, check=True, timeout=90)
        with closing(sqlite3.connect(database)) as db:
            rows = db.execute("""SELECT s.data,s.dag_hash,v.version_number,v.bundle_name,c.source_code,
                d.timetable_type,d.timetable_summary,d.timetable_description,d.timetable_periodic,d.timetable_asset_gated,
                d.next_dagrun,d.next_dagrun_create_after,d.next_dagrun_data_interval_start,
                d.next_dagrun_data_interval_end FROM dag d JOIN serialized_dag s USING(dag_id)
                JOIN dag_version v ON v.id=s.dag_version_id JOIN dag_code c ON c.dag_version_id=v.id
                ORDER BY d.dag_id""").fetchall()
            if native and not single:
                event = next(
                    row
                    for row in rows
                    if json.loads(row[0])["dag"]["dag_id"] == "events"
                )
                assert event[6] == "2 events"
                assert event[7].startswith("2 events between 2030-02-01")
                assert event[-1] == "2030-02-01 00:00:00.000000"
                restored = _child(
                    """
import json
import sqlite3
from airflow.models.serialized_dag import SerializedDagModel
from airflow.serialization.serialized_objects import DagSerialization

with sqlite3.connect("airflow.db") as db:
    data, = db.execute("SELECT data FROM serialized_dag WHERE dag_id='events'").fetchone()
payload = json.loads(data)
timetable = DagSerialization.from_dict(payload).timetable
print(json.dumps([SerializedDagModel.hash(payload), timetable.summary, timetable.description,
                  [date.isoformat() for date in timetable.event_dates], timetable.restrict_to_events]))
""",
                    cwd=home,
                )
                assert restored == [
                    event[1],
                    event[6],
                    event[7],
                    ["2030-02-01T00:00:00+00:00", "2030-03-01T00:00:00+00:00"],
                    False,
                ]
                rows.remove(event)
                midnight = next(
                    row
                    for row in rows
                    if json.loads(row[0])["dag"]["dag_id"] == "midnight"
                )
                assert (
                    json.loads(midnight[0])["dag"]["timetable"]["__var"]["delta"][
                        "hour"
                    ]
                    == 0
                )
                assert midnight[-1] == (
                    "2024-02-29 00:00:00.000000"
                    if interval
                    else "2024-01-31 12:00:00.000000"
                )
                rows.remove(midnight)
            assert len(rows) == (1 if single else 19 + interval)
            if not single:
                assert db.execute(
                    "SELECT next_dagrun, next_dagrun_create_after FROM dag WHERE dag_id='expired'"
                ).fetchone() == (None, None)
            # The minute is random, but each tick must be in the local midnight hour.
            for index, (data, *metadata) in enumerate(rows):
                if json.loads(data)["dag"]["dag_id"] == "random_tick":
                    start, end = metadata[-2:]
                    assert start.startswith("2024-01-01 15:")
                    if interval and native:
                        assert end.startswith("2024-01-02 15:")
                    elif interval:
                        # Stock croniter can redraw the minute on the same day.
                        assert end > start and end[11:14] == "15:"
                    else:
                        assert start == end
                    rows[index] = (data, *metadata[:-4])
            runs = db.execute(
                "SELECT logical_date,data_interval_start,data_interval_end FROM dag_run"
            ).fetchall()
            assert len(runs) == 1
            refs = db.execute("""SELECT r.dag_id,a.name,a.uri,a."group",json(a.extra),
                json(r.allow_producer_teams),r.allow_global_producers
                FROM dag_schedule_asset_reference r JOIN asset a ON a.id=r.asset_id
                ORDER BY r.dag_id,a.name,a.uri""").fetchall()

            def resolve_id(obj):
                if "asset" in obj:
                    asset = obj["asset"]
                    assert db.execute(
                        'SELECT name,uri,"group" FROM asset WHERE id=?',
                        (asset.pop("id"),),
                    ).fetchone() == (asset["name"], asset["uri"], asset["group"])
                return obj

            expressions = {
                key: json.loads(expr, object_hook=resolve_id)
                for key, expr in db.execute(
                    "SELECT dag_id,asset_expression FROM dag WHERE asset_expression IS NOT NULL"
                )
                if expr != "null"
            }
            assert len(refs) == (0 if single else 8)
            mappings = [
                (key, json.loads(info), *flags)
                for key, info, *flags in db.execute(
                    "SELECT dag_id,partition_mapper_info,timetable_partitioned,next_dagrun_partition_key,next_dagrun_partition_date FROM dag WHERE dag_id NOT IN ('events','midnight') ORDER BY dag_id"
                )
            ]
            references = db.execute("""
                SELECT dag_id,name FROM dag_schedule_asset_name_reference
                UNION ALL SELECT dag_id,uri FROM dag_schedule_asset_uri_reference
                UNION ALL SELECT dag_id,name FROM dag_schedule_asset_alias_reference JOIN asset_alias ON alias_id=id
                ORDER BY 1,2""").fetchall()
            watchers = db.execute("""
                SELECT a.name,w.name,t.classpath,t.queue FROM asset_watcher w
                JOIN trigger t ON w.trigger_id=t.id JOIN asset a ON a.id=w.asset_id
                ORDER BY 1,2""").fetchall()
            assert len(watchers) == (0 if single else 1)
            return (
                mappings,
                watchers,
                references,
                [(json.loads(data), *metadata) for data, *metadata in rows],
                runs,
                refs,
                expressions,
            )

    expected = collect(False)
    assert collect(True) == expected


def test_local_processor_refresh(tmp_path, compat_runtime, migrated_db_factory):
    import sqlite3
    from contextlib import closing

    python, _, env = compat_runtime
    bundles = []
    for name in ("first", "second", "empty"):
        root = tmp_path / name
        root.mkdir()
        bundles.append(
            {
                "name": name,
                "classpath": "airflow.dag_processing.bundles.local.LocalDagBundle",
                "kwargs": {"path": str(root)},
            }
        )
        if name != "empty":
            (root / "same.py").write_text(
                f'from airflow.sdk import DAG\ndag = DAG("{name}", schedule=None)\n'
            )
    (tmp_path / "first/same.py").write_text(
        'from airflow.sdk import Asset, DAG\ndag = DAG("first", schedule=Asset("feed"), is_paused_upon_creation=False)\n'
    )
    watched_file = tmp_path / "second/same.py"
    original = (
        watched_file.read_text()
        + 'from airflow.sdk import Asset\nother = DAG("shared", schedule=Asset("feed"), is_paused_upon_creation=False)\n'
    )
    watcher_source = """
from airflow.sdk import DAG, Asset, AssetWatcher
from airflow.triggers.base import BaseEventTrigger, TriggerEvent

class Ready(BaseEventTrigger):
    def serialize(self):
        return "feed.Ready", {"name": "feed"}

    async def run(self):
        yield TriggerEvent("ready")

"""
    watched_file.write_text(
        watcher_source
        + """
feed = Asset("feed", watchers=[AssetWatcher("ready", Ready())])
dag = DAG("second", schedule=feed, is_paused_upon_creation=False)
other = DAG("shared", schedule=Asset("feed"), is_paused_upon_creation=False)
"""
    )

    def watched_dag(name):
        return (
            watcher_source
            + f'feed = Asset("{name}", watchers=[AssetWatcher("{name}", Ready())])\ndag = DAG("{name}", schedule=feed, is_paused_upon_creation=False)\n'
        )

    failed_file = tmp_path / "first/failed.py"
    removed_file = tmp_path / "empty/removed.py"
    failed_file.write_text(watched_dag("failed"))
    removed_file.write_text(watched_dag("removed"))
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__DAG_PROCESSOR__STALE_DAG_THRESHOLD="0",
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_CONFIG_LIST=json.dumps(bundles),
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    with closing(sqlite3.connect(database)) as db:
        for broken in (False, True):
            if broken:
                failed_file.write_text(
                    'from airflow.sdk import DAG\nraise ValueError("failed")\n'
                )
                removed_file.unlink()
                watched_file.write_text(original)
                (tmp_path / "first/same.py").write_text(
                    'from airflow.sdk import DAG\nraise ValueError("failed")\n'
                )
            subprocess.run(
                [python, "-m", "riir_airflow", "dag-processor"],
                cwd=tmp_path,
                env=env,
                check=True,
                timeout=90,
            )
            assert db.execute(
                "SELECT name FROM asset_watcher ORDER BY name"
            ).fetchall() == ([] if broken else [("failed",), ("ready",), ("removed",)])
            assert db.execute(
                "SELECT name FROM dag_bundle WHERE active AND last_refreshed IS NOT NULL ORDER BY name"
            ).fetchall() == [("empty",), ("first",), ("second",)]
            assert db.execute(
                """SELECT dag_id, bundle_name, relative_fileloc, has_import_errors
                   FROM dag ORDER BY dag_id"""
            ).fetchall() == [
                ("failed", "first", "failed.py", broken),
                ("first", "first", "same.py", broken),
                ("removed", "empty", "removed.py", False),
                ("second", "second", "same.py", False),
                ("shared", "second", "same.py", False),
            ]
            assert db.execute("SELECT count(*) FROM dag_run").fetchone() == (0,)


@pytest.mark.parametrize("stock", [True, False], ids=["airflow", "compat"])
def test_processor_removed_dags(tmp_path, compat_runtime, migrated_db_factory, stock):
    import sqlite3
    from contextlib import closing

    python, _, env = compat_runtime
    bundles = []
    for name in ("a", "b"):
        root = tmp_path / name
        root.mkdir()
        bundles.append(
            dict(
                name=name,
                classpath="airflow.dag_processing.bundles.local.LocalDagBundle",
                kwargs={"path": str(root)},
            )
        )
        (root / "same.py").write_text(
            f'from airflow.sdk import DAG\ndag = DAG("{name}", schedule=None)\n'
        )
    broken = tmp_path / "a/broken.py"
    broken.write_text(
        'from airflow.sdk import DAG\nraise ValueError("parse failure")\n'
    )
    sibling = tmp_path / "a/sibling.py"
    sibling.write_text(
        'from airflow.sdk import DAG\nraise ValueError("sibling failure")\n'
    )
    source = tmp_path / "a/dynamic.py"
    keep = """from airflow.sdk import DAG, TaskGroup, task

@task
def item():
    return 1

def grouped(name):
    with DAG(name, schedule=None) as dag:
        with TaskGroup("left"):
            a = item.override(task_id="a")()
            b = item.override(task_id="b")()
        with TaskGroup("right"):
            c = item.override(task_id="c")()
            d = item.override(task_id="d")()
        # Only the groups form a cycle.
        a >> c
        d >> b
    return dag

keep = grouped("keep")
"""
    source.write_text(keep + 'removed = grouped("removed")\n')
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__SCHEDULER__PARSING_CLEANUP_INTERVAL="0",
        AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_CONFIG_LIST=json.dumps(bundles),
    )
    database = migrated_db_factory.prepare(tmp_path, env)

    def refresh(threshold, selected=False):
        settings = dict(env, AIRFLOW__DAG_PROCESSOR__STALE_DAG_THRESHOLD=str(threshold))
        if stock:
            command = [
                sys.executable,
                "-m",
                "airflow",
                "dag-processor",
                "--num-runs",
                "1",
            ]
            if selected:
                command.extend(["-B", "a"])
        else:
            command = [python, "-m", "riir_airflow", "dag-processor"]
            if selected:
                settings["AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_CONFIG_LIST"] = json.dumps(
                    bundles[:1]
                )
        subprocess.run(command, env=settings, cwd=tmp_path, check=True, timeout=90)

    with closing(sqlite3.connect(database)) as db:

        def history():
            return db.execute("""SELECT d.dag_id,v.id,s.id,r.run_id,r.state FROM dag d
                JOIN dag_version v USING(dag_id) JOIN serialized_dag s ON s.dag_version_id=v.id
                LEFT JOIN dag_run r ON r.created_dag_version_id=v.id
                WHERE d.dag_id IN ('a','b','removed') ORDER BY d.dag_id""").fetchall()

        def warnings():
            return db.execute(
                "SELECT dag_id FROM dag_warning WHERE warning_type='task group cycle' ORDER BY dag_id"
            ).fetchall()

        def errors():
            return db.execute(
                "SELECT filename,id,stacktrace,bundle_name FROM import_error ORDER BY filename"
            ).fetchall()

        def parsed():
            return {
                dag: (stamp, duration)
                for dag, stamp, duration in db.execute(
                    "SELECT dag_id,last_parsed_time,last_parse_duration FROM dag"
                )
            }

        refresh(0)
        initial = parsed()
        assert all(stamp and duration > 0 for stamp, duration in initial.values())
        assert initial["keep"][1] == initial["removed"][1]
        db.execute("UPDATE dag SET last_parse_duration=NULL WHERE dag_id='keep'")
        db.commit()
        assert warnings() == [("keep",), ("removed",)]
        original = errors()
        assert [(row[3], row[0]) for row in original] == [
            ("a", "broken.py"),
            ("a", "sibling.py"),
        ]
        broken.write_text(
            'from airflow.sdk import DAG\nraise ValueError("updated failure")\n'
        )
        subprocess.run(
            [sys.executable, "-m", "airflow", "dags", "trigger", "a"],
            cwd=tmp_path,
            env=env,
            check=True,
            timeout=90,
        )
        before = history()
        assert [row[0] for row in before] == ["a", "b", "removed"]
        assert before[0][-2] and before[0][-1] == "queued"
        for name in ("a", "b"):
            (tmp_path / name / "same.py").unlink()
        source.write_text(keep)
        for threshold in (86400, 0):
            refresh(threshold, selected=True)
            latest = parsed()
            assert latest["keep"][1] > 0
            for dag in ("a", "b", "removed"):
                assert latest[dag] == initial[dag]
            current = errors()
            assert [row[:2] for row in current] == [row[:2] for row in original]
            assert "updated failure" in current[0][2]
            assert "sibling failure" in current[1][2]
            assert db.execute(
                "SELECT dag_id,is_stale,has_import_errors FROM dag ORDER BY dag_id"
            ).fetchall() == [
                ("a", 1, 0),
                ("b", 0, 0),
                ("keep", 0, 0),
                ("removed", threshold == 0, 0),
            ]
            assert history() == before
            assert warnings() == (
                [("keep",)] if threshold == 0 else [("keep",), ("removed",)]
            )

        broken.write_text(
            'from airflow.sdk import DAG\ndag = DAG("fixed", schedule=None)\n'
        )
        source.write_text('from airflow.sdk import DAG\nraise ValueError("broken")\n')
        refresh(86400, selected=True)
        assert parsed()["keep"] == latest["keep"]
        assert warnings() == []
        remaining = errors()
        assert [row[0] for row in remaining] == ["dynamic.py", "sibling.py"]
        assert remaining[1][1] == original[1][1]
        sibling.unlink()
        source.write_text(keep)
        refresh(86400, selected=True)
        recovered = parsed()["keep"]
        assert recovered[0] > latest["keep"][0] and recovered[1] > 0
        assert errors() == []
        assert warnings() == [("keep",)]


def test_processor_unreadable_archive(tmp_path, compat_runtime):
    import sqlite3
    from contextlib import closing
    from zipfile import ZipFile

    python, _, env = compat_runtime
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__DAG_PROCESSOR__STALE_DAG_THRESHOLD="0",
    )
    archive = tmp_path / "dags/bundle.zip"
    archive.parent.mkdir()
    for members in (("one", "two"), None, ("two",)):
        if members is None:
            archive.write_bytes(b"unreadable")
        else:
            with ZipFile(archive, "w") as bundle:
                for name in members:
                    bundle.writestr(
                        f"{name}.py",
                        f'from airflow.sdk import DAG\ndag = DAG("{name}", schedule=None)\n',
                    )
        subprocess.run(
            [python, "-m", "riir_airflow", "dag-processor"],
            cwd=tmp_path,
            env=env,
            check=True,
            timeout=90,
        )
        with closing(sqlite3.connect(tmp_path / "airflow.db")) as db:
            assert db.execute(
                "SELECT dag_id,is_stale,has_import_errors FROM dag ORDER BY dag_id"
            ).fetchall() == [("one", members == ("two",), 0), ("two", 0, 0)]


@pytest.mark.parametrize("stock", [True, False], ids=["airflow", "compat"])
def test_external_bundle_refresh(tmp_path, compat_runtime, migrated_db_factory, stock):
    import sqlite3
    from contextlib import closing
    from pathlib import Path

    python, _, env = compat_runtime
    database = migrated_db_factory.prepare(tmp_path, env)
    bundles = [
        dict(
            name=name,
            classpath="external_bundle.ExternalBundle",
            kwargs=dict(source=str(tmp_path / name), versioned=name == "versioned"),
        )
        for name in ("versioned", "plain")
    ]
    env = dict(
        env,
        PYTHONPATH=str(Path(__file__).parent / "probes"),
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_STORAGE_PATH=str(tmp_path / "storage"),
        AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_CONFIG_LIST=json.dumps(bundles),
        AIRFLOW__CORE__MIN_SERIALIZED_DAG_UPDATE_INTERVAL="0",
    )
    command = (
        [sys.executable, "-m", "airflow", "dag-processor", "--num-runs", "1"]
        if stock
        else [python, "-m", "riir_airflow", "dag-processor"]
    )
    with closing(sqlite3.connect(database)) as db:
        history = None
        for revision in ("one", "offline", "two"):
            (tmp_path / "versioned").write_text(revision)
            (tmp_path / "plain").write_text("current")
            subprocess.run(command, env=env, cwd=tmp_path, check=True, timeout=90)
            expected = "one" if revision == "offline" else revision
            assert db.execute("""SELECT d.dag_id,d.relative_fileloc,b.version,d.bundle_version,
                    v.bundle_version,json_extract(v.version_data,'$.revision')
                FROM dag d JOIN dag_bundle b ON b.name=d.bundle_name
                JOIN dag_version v USING(dag_id)
                WHERE b.active AND b.last_refreshed IS NOT NULL AND NOT d.is_stale
                ORDER BY d.dag_id""").fetchall() == [
                ("plain", "probe.py", None, None, None, None),
                ("versioned", "probe.py", expected, expected, expected, expected),
            ]
            rows = db.execute("""SELECT v.id,s.id,c.id,c.source_code FROM dag_version v
                JOIN serialized_dag s ON s.dag_version_id=v.id
                JOIN dag_code c ON c.dag_version_id=v.id ORDER BY v.dag_id""").fetchall()
            assert len(rows) == 2
            if history is not None:
                assert rows == history
            history = rows


def test_external_bundle_worker(tmp_path, compat_runtime):
    from pathlib import Path

    python, _, env = compat_runtime
    probes = Path(__file__).parent / "probes"
    probe = tmp_path / "manual.py"
    probe.write_text(
        (probes / "dags/bundle_test_probe.py")
        .read_text()
        .replace("dag.test(**options)", "dag.test(use_executor=True, **options)")
    )
    config = dict(
        name="external",
        classpath="external_bundle.TaskBundle",
        kwargs=dict(source=str(probe), versioned=True),
    )
    subprocess.run(
        [python, probe],
        cwd=tmp_path,
        env=dict(
            env,
            PYTHONPATH=str(probes),
            AIRFLOW_HOME=str(tmp_path),
            AIRFLOW__CORE__LOAD_EXAMPLES="False",
            AIRFLOW__CORE__EXECUTOR="LocalExecutor",
            AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_STORAGE_PATH=str(tmp_path / "storage"),
            AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_CONFIG_LIST=json.dumps([config]),
            DAG_TEST_NATIVE="True",
        ),
        check=True,
        timeout=90,
    )


@pytest.mark.parametrize("stock", [True, False], ids=["airflow", "compat"])
def test_processor_serialization_failure(
    tmp_path, compat_runtime, migrated_db_factory, stock
):
    import sqlite3
    from contextlib import closing

    python, _, env = compat_runtime
    root = tmp_path / "dags"
    root.mkdir()
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__CORE__DAGS_FOLDER=str(root),
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    command = (
        [sys.executable, "-m", "airflow", "dag-processor", "--num-runs", "1"]
        if stock
        else [python, "-m", "riir_airflow", "dag-processor"]
    )

    def refresh():
        subprocess.run(command, env=env, cwd=tmp_path, check=True, timeout=90)

    source = root / "schedule.py"
    valid = 'from airflow.sdk import DAG\ndag = DAG("scheduled", schedule=None)\n'
    source.write_text(valid)
    with closing(sqlite3.connect(database)) as db:

        def history():
            return db.execute("""SELECT v.id,s.id,s.dag_hash,d.last_parsed_time
                FROM dag d JOIN dag_version v USING(dag_id)
                JOIN serialized_dag s ON s.dag_version_id=v.id
                WHERE d.dag_id='scheduled'""").fetchall()

        refresh()
        before = history()
        assert len(before) == 1
        source.write_text("""from airflow.sdk import DAG
from airflow.sdk.bases.timetable import BaseTimetable
from airflow.timetables.base import Timetable

class Unregistered(Timetable, BaseTimetable):
    def next_dagrun_info(self, *, last_automated_data_interval, restriction):
        return None

dag = DAG("scheduled", schedule=Unregistered())
""")
        (root / "healthy.py").write_text(
            'from airflow.sdk import DAG\ndag = DAG("healthy", schedule=None)\n'
        )
        refresh()
        assert db.execute(
            "SELECT dag_id,is_stale,has_import_errors FROM dag ORDER BY dag_id"
        ).fetchall() == [("healthy", 0, 0), ("scheduled", 1, 1)]
        assert history() == before
        assert db.execute(
            "SELECT dag_id FROM serialized_dag ORDER BY dag_id"
        ).fetchall() == [("healthy",), ("scheduled",)]
        [(filename, trace)] = db.execute("SELECT filename,stacktrace FROM import_error")
        assert filename == "schedule.py" and "Unregistered" in trace
        source.write_text(valid)
        refresh()
        assert not db.execute("SELECT 1 FROM import_error").fetchall()
        assert history()[0][-1] != before[0][-1]
        assert db.execute(
            "SELECT is_stale,has_import_errors FROM dag WHERE dag_id='scheduled'"
        ).fetchone() == (0, 0)
