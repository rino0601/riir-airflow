import os
import subprocess
import sys

import pytest


@pytest.mark.parametrize("startup", ["airflow", "riir", "provider-first"])
def test_trigger_module_contract(startup, tmp_path):
    subprocess.run(
        [
            sys.executable,
            "-c",
            """
import asyncio
import importlib
import pickle
import sys
from dataclasses import asdict
from datetime import UTC, datetime, timedelta
from types import SimpleNamespace

import pytest
from pydantic import BaseModel, TypeAdapter, ValidationError

startup = sys.argv[1]
if startup == "provider-first":
    from airflow.providers.standard.triggers.temporal import DateTimeTrigger
    from airflow.triggers import base as original
if startup != "airflow":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

from airflow.providers.standard.triggers.temporal import DateTimeTrigger
from airflow.triggers import base, shared_stream
from airflow.triggers.base import (
    BaseEventTrigger,
    BaseTrigger,
    DiscrimatedTriggerEvent,
    StartTriggerArgs,
    TaskFailedEvent,
    TaskSkippedEvent,
    TaskSuccessEvent,
    TriggerEvent,
    trigger_event_discriminator,
)
from airflow.utils.state import TaskInstanceState

assert importlib.import_module("airflow.triggers.base") is base
if startup == "provider-first":
    assert base is original
assert shared_stream.reject_shared_stream_event() is None

with pytest.raises(TypeError, match="abstract"):
    BaseTrigger()

class ProviderStyle(BaseTrigger):
    def __init__(self, value):
        self.value = value

    def serialize(self):
        return ("example.ProviderStyle", {"value": self.value})

    async def run(self):
        yield TriggerEvent(self.value)

trigger = ProviderStyle(42)
assert trigger.queue is None and trigger.trigger_queue_inherited_from_task
assert trigger.task is trigger.task_instance is None
assert repr(trigger) == "<example.ProviderStyle value=42>"
trigger.task_instance = SimpleNamespace(task_id="task")
assert trigger.task_id == "task" and trigger.task is None

class EventSource(BaseEventTrigger):
    def serialize(self):
        return ("example.EventSource", {})

    async def run(self):
        yield TriggerEvent("poll")

source = EventSource(queue="events")
assert source.queue == "events"
assert not source.trigger_queue_inherited_from_task
assert source.shared_stream_key() is None
with pytest.raises(NotImplementedError, match="EventSource"):
    source.create_shared_stream_producer({})

moment = datetime(2000, 1, 1, tzinfo=UTC)
assert BaseEventTrigger.hash("example.EventSource", {"moment": moment}) == (
    BaseEventTrigger.hash("example.EventSource", {"moment": {"__type": "datetime", "__var": 946684800.0}})
)

args = StartTriggerArgs(
    "airflow.providers.standard.triggers.temporal.DateTimeTrigger",
    "execute_complete",
    {"target_time": "{{ when }}", "missing": True},
    timeout=timedelta(minutes=1),
)
assert asdict(pickle.loads(pickle.dumps(args))) == asdict(args)
provider = DateTimeTrigger(target_time=args.trigger_kwargs["target_time"], end_from_trigger=True)
assert isinstance(provider, BaseTrigger)
path, kwargs = provider.serialize()
module_name, _, class_name = path.rpartition(".")
assert type(provider) is getattr(importlib.import_module(module_name), class_name)
assert kwargs == {"target_time": "{{ when }}", "end_from_trigger": True}
task = SimpleNamespace(
    template_fields=("missing", "target_time", "end_from_trigger"),
    template_ext=(),
    start_trigger_args=args,
)
provider.task_instance = SimpleNamespace(task=task, task_id="wait")
assert provider.task is task
assert provider.task_id == "wait"
assert provider.template_fields == ("target_time",)
args.trigger_kwargs = {"__type": "dict", "__var": args.trigger_kwargs}
provider.task_instance = SimpleNamespace(task=task, task_id="wait")
assert provider.template_fields == ("target_time",)
provider.render_template_fields({"when": moment.isoformat()})
assert provider.target_time == moment.isoformat()

async def exercise():
    assert [event async for event in trigger.run()] == [TriggerEvent(42)]
    assert await trigger.cleanup() is None
    assert await trigger.on_kill() is None
    with pytest.raises(NotImplementedError, match="EventSource"):
        await anext(source.open_shared_stream({}))
    with pytest.raises(NotImplementedError, match="EventSource"):
        await anext(source.filter_shared_stream(trigger.run()))
    assert [event async for event in provider.run()] == [TaskSuccessEvent()]

asyncio.run(exercise())

class Envelope(BaseModel):
    event: DiscrimatedTriggerEvent

adapter = TypeAdapter(DiscrimatedTriggerEvent)
plain = TriggerEvent({"key": [1]})
assert repr(plain) == "TriggerEvent<{'key': [1]}>"
assert trigger_event_discriminator(plain) == "_event_"
assert trigger_event_discriminator({"payload": 42}) == "_event_"
assert trigger_event_discriminator(42) is None
assert adapter.validate_json(adapter.dump_json(plain)) == plain
assert TriggerEvent.model_validate_json(plain.model_dump_json()) == plain
assert adapter.validate_python({"payload": None}) == TriggerEvent(None)
assert Envelope(event=plain).model_dump() == {"event": {"payload": {"key": [1]}}}
with pytest.raises(ValidationError, match="union_tag_not_found"):
    adapter.validate_python(42)
for cls, state in [
    (TaskSuccessEvent, TaskInstanceState.SUCCESS),
    (TaskFailedEvent, TaskInstanceState.FAILED),
    (TaskSkippedEvent, TaskInstanceState.SKIPPED),
]:
    event = cls(xcoms={"message": "done"})
    assert event.payload == state.value
    assert event.task_instance_state == state
    assert trigger_event_discriminator(event) == state
    assert trigger_event_discriminator({"task_instance_state": state.value}) == state.value
    assert event.model_dump(mode="json") == {
        "task_instance_state": state.value,
        "xcoms": {"message": "done"},
    }
    assert adapter.validate_json(adapter.dump_json(event)) == event
    assert cls.model_validate_json(event.model_dump_json()) == event
    assert cls().model_dump()["xcoms"] is None
    assert event.model_dump()["task_instance_state"] is event.task_instance_state
    envelope = Envelope(event=event)
    assert Envelope.model_validate_json(envelope.model_dump_json()) == envelope
    assert envelope.model_dump()["event"] == event.model_dump()
    assert adapter.validate_python(event) is event
    with pytest.raises(ValueError):
        cls(task_instance_state="unknown")
    with pytest.raises(ValueError, match="payload"):
        cls(payload="unexpected")
with pytest.raises(ValidationError, match="union_tag_invalid"):
    adapter.validate_python({"task_instance_state": "unknown"})
""",
            startup,
        ],
        env={**os.environ, "AIRFLOW_HOME": str(tmp_path)},
        check=True,
        timeout=45,
    )
