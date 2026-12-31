import os
import subprocess
import sys
from textwrap import dedent

import pytest


@pytest.mark.parametrize("startup", ["upstream", "riir"])
def test_deadline_contract(tmp_path, startup):
    (tmp_path / "deadline_plugin.py").write_text(
        dedent("""
        from dataclasses import dataclass
        from datetime import timedelta

        from airflow.plugins_manager import AirflowPlugin
        from airflow.sdk import BaseDeadlineReference, DeadlineReference, deadline_reference

        @deadline_reference(DeadlineReference.TYPES.DAGRUN_QUEUED)
        @dataclass
        class QueuedReference(BaseDeadlineReference):
            delay: int = 7

            def serialize_reference(self):
                return dict(super().serialize_reference(), delay=self.delay)

            @classmethod
            def deserialize_reference(cls, reference_data):
                return cls(delay=reference_data["delay"])

            def _evaluate_with(self, *, session, dagrun):
                return dagrun.queued_at + timedelta(seconds=self.delay)

        class DeadlinePlugin(AirflowPlugin):
            name = "deadline_plugin"
            deadline_references = [QueuedReference]
        """)
    )
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            """
import copy
import pickle
import sys
import weakref
from dataclasses import replace
from datetime import UTC, datetime, timedelta
from types import SimpleNamespace

import pendulum
import pytest

mode = sys.argv[1]
if mode == "upstream":
    from attrs.exceptions import FrozenInstanceError
else:
    from dataclasses import FrozenInstanceError
if mode != "upstream":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

import airflow.sdk as sdk
from airflow.sdk.definitions import deadline
from airflow.sdk.exceptions import RemovedInAirflow4Warning

assert sys.modules["airflow.sdk.definitions.deadline"] is deadline
for name in ("BaseDeadlineReference", "DeadlineAlert", "DeadlineReference", "deadline_reference"):
    assert getattr(sdk, name) is getattr(deadline, name)

from airflow.sdk import (
    DAG, BaseDeadlineReference, DeadlineAlert, DeadlineReference, SyncCallback, deadline_reference,
)
from airflow.serialization.serialized_objects import BaseSerialization, DagSerialization
from airflow.sdk.definitions.deadline import AverageRuntimeDeadline, FixedDatetimeDeadline, VariableInterval

assert deadline.DeadlineReferenceType is BaseDeadlineReference
assert deadline.DeadlineReferenceTypes == tuple[type[BaseDeadlineReference], ...]
logical = DeadlineReference.DAGRUN_LOGICAL_DATE
assert logical.serialize_reference() == {"reference_type": "DagRunLogicalDateDeadline"}
assert type(logical) in DeadlineReference.TYPES.DAGRUN_CREATED
assert type(DeadlineReference.DAGRUN_QUEUED_AT) in DeadlineReference.TYPES.DAGRUN_QUEUED
assert hash(logical) == hash(type(logical).deserialize_reference({}))
dt = datetime(2026, 2, 3, 4, 5, 6, 123456, tzinfo=UTC)
fixed = DeadlineReference.FIXED_DATETIME(dt=dt)
assert fixed.serialize_reference() == {"reference_type": "FixedDatetimeDeadline", "datetime": dt.timestamp()}
assert FixedDatetimeDeadline.deserialize_reference(reference_data=fixed.serialize_reference()) == fixed
early = FixedDatetimeDeadline.deserialize_reference({"datetime": -0.125})
assert early == DeadlineReference.FIXED_DATETIME(datetime(1969, 12, 31, 23, 59, 59, 875000, tzinfo=UTC))
assert early.serialize_reference()["datetime"] == -0.125
with pytest.raises(TypeError):
    FixedDatetimeDeadline.deserialize_reference({"datetime": "0"})
assert pickle.loads(pickle.dumps(fixed)) == fixed
assert replace(fixed, _datetime=dt + timedelta(seconds=1)) != fixed

average = DeadlineReference.AVERAGE_RUNTIME(max_runs=5, min_runs=2)
assert average.serialize_reference() == {"reference_type": "AverageRuntimeDeadline", "max_runs": 5, "min_runs": 2}
assert AverageRuntimeDeadline.deserialize_reference(average.serialize_reference()) == average
assert AverageRuntimeDeadline.deserialize_reference({}) == DeadlineReference.AVERAGE_RUNTIME()
with pytest.raises(ValueError):
    DeadlineReference.AVERAGE_RUNTIME(min_runs=0)

@deadline_reference
class CreatedReference(BaseDeadlineReference):
    pass

@deadline_reference()
class DefaultReference(BaseDeadlineReference):
    pass

assert type(DeadlineReference.CreatedReference) is CreatedReference
assert DefaultReference in DeadlineReference.TYPES.DAGRUN_CREATED

class NeedsParameters(BaseDeadlineReference):
    def __init__(self, required):
        self.required = required

with pytest.raises(TypeError) as error:
    deadline_reference(NeedsParameters)
assert isinstance(error.value.__cause__, TypeError)
with pytest.raises(ValueError):
    deadline_reference(int)

interval = VariableInterval("test_deadline_seconds")
same_interval = VariableInterval(key=interval.key)
assert same_interval == interval and hash(same_interval) == hash(interval)
assert interval != VariableInterval("other")
assert repr(interval) == "VariableInterval(key='test_deadline_seconds')"
assert not hasattr(interval, "__dict__")
assert weakref.ref(interval)() is interval
assert copy.copy(interval) == copy.deepcopy(interval) == interval
assert interval.__getstate__() == {"key": interval.key}
with pytest.raises(TypeError):
    VariableInterval()
with pytest.raises(FrozenInstanceError):
    del interval.key
assert pickle.loads(pickle.dumps(interval)) == interval
with pytest.raises(FrozenInstanceError):
    interval.key = "another_key"
with pytest.warns(RemovedInAirflow4Warning, match="VariableInterval.resolve"):
    assert interval.resolve() == timedelta(seconds=37)
with pytest.warns(RemovedInAirflow4Warning), pytest.raises(ValueError):
    VariableInterval("test_deadline_invalid").resolve()

callback = SyncCallback("builtins.print")
with pytest.warns(RemovedInAirflow4Warning, match="Passing a number") as captured:
    numeric = DeadlineAlert(logical, 1.5, callback)
assert captured[0].filename == "<string>"
assert numeric.interval == timedelta(seconds=1.5)
assert type(DeadlineAlert(logical, pendulum.duration(seconds=2), callback).interval) is timedelta
with pytest.raises(ValueError):
    DeadlineAlert(logical, True, callback)

class SyncSubclass(SyncCallback):
    pass

with pytest.raises(ValueError):
    DeadlineAlert(logical, interval, SyncSubclass("builtins.print"))
alert = DeadlineAlert(reference=fixed, interval=interval, callback=callback, name="named")
same = DeadlineAlert(DeadlineReference.FIXED_DATETIME(dt + timedelta(days=1)), interval, callback)
assert alert == same
assert hash(alert) == hash(same)
dag = DAG("deadline_contract", schedule=None, deadline=alert)
assert dag.deadline == [alert]
serialized = DagSerialization.serialize_dag(dag)["deadline"][0]
assert serialized["name"] == "named"
assert serialized["reference"] == fixed.serialize_reference()
assert serialized["interval"]["__data__"] == {"key": interval.key}

from airflow.plugins_manager import ensure_plugins_loaded

ensure_plugins_loaded()
queued = DeadlineReference.QueuedReference
assert type(queued) in DeadlineReference.TYPES.DAGRUN_QUEUED
assert type(queued) in DeadlineReference.TYPES.DAGRUN
custom_alert = DeadlineAlert(replace(queued, delay=4), timedelta(seconds=1), callback)
decoded = BaseSerialization.deserialize(BaseSerialization.serialize(custom_alert))
assert decoded.reference.evaluate_with(
    session=None, dagrun=SimpleNamespace(queued_at=dt), interval=decoded.interval,
) == dt + timedelta(seconds=5)
""",
            startup,
        ],
        env={
            **os.environ,
            "AIRFLOW__CORE__PLUGINS_FOLDER": str(tmp_path),
            "AIRFLOW_VAR_TEST_DEADLINE_SECONDS": "37",
            "AIRFLOW_VAR_TEST_DEADLINE_INVALID": "not an integer",
        },
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


def test_callbacks_without_airflow(compat_runtime):
    python, _, env = compat_runtime
    subprocess.run(
        [
            python,
            "-I",
            "-c",
            """
from datetime import timedelta
from riir_airflow._bootstrap import activate

activate()
from airflow.sdk import AsyncCallback, SyncCallback, DeadlineAlert, DeadlineReference, DAG

async def notify():
    pass

callback = AsyncCallback(notify, {"b": 1, "a": 2}, queue="urgent")
alert = DeadlineAlert(DeadlineReference.DAGRUN_LOGICAL_DATE, timedelta(hours=1), callback)
assert DAG("alerts", deadline=alert).deadline
assert callback.serialize() == {"path": "__main__.notify", "kwargs": {"a": 2, "b": 1}, "queue": "urgent"}
assert AsyncCallback.deserialize(callback.serialize(), 1) == callback
assert hash(callback) == hash(AsyncCallback(" __main__.notify ", {"a": 2, "b": 1}, queue="urgent"))
sync = SyncCallback("worker_only.notify", executor="local")
assert sync.serialize() == {"path": "worker_only.notify", "kwargs": {}, "executor": "local"}
assert AsyncCallback.deserialize({"path": "builtins.print"}, version=1).path == "builtins.print"
for error, factory, target, kwargs in [
    (AttributeError, AsyncCallback, print, {}),
    (AttributeError, AsyncCallback, "builtins.print", {}),
    (AttributeError, SyncCallback, "builtins.True", {}),
    (ImportError, SyncCallback, "bad-path", {}),
    (ValueError, SyncCallback, print, {"context": None}),
]:
    try:
        factory(target, kwargs)
    except error:
        continue
    raise AssertionError(target)
""",
        ],
        env=env,
        check=True,
    )
