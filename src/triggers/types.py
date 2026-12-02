# Licensed to the Apache Software Foundation (ASF) under one
# or more contributor license agreements.  See the NOTICE file
# distributed with this work for additional information
# regarding copyright ownership.  The ASF licenses this file
# to you under the Apache License, Version 2.0 (the
# "License"); you may not use this file except in compliance
# with the License.  You may obtain a copy of the License at
#
#   http://www.apache.org/licenses/LICENSE-2.0
#
# Unless required by applicable law or agreed to in writing,
# software distributed under the License is distributed on an
# "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY
# KIND, either express or implied.  See the License for the
# specific language governing permissions and limitations
# under the License.
# Native callbacks are provided by the module initializer.
# ruff: noqa: F821
from __future__ import annotations

from abc import ABC, abstractmethod
from collections.abc import AsyncIterator, Hashable
from dataclasses import dataclass
from datetime import timedelta
from typing import TYPE_CHECKING, Annotated, Any

from airflow.sdk.definitions._internal.templater import Templater
from airflow.utils.log.logging_mixin import LoggingMixin
from airflow.utils.state import TaskInstanceState
from pydantic import BaseModel, Discriminator, JsonValue, Tag, model_serializer

if TYPE_CHECKING:
    import jinja2
    from airflow.models.taskinstance import TaskInstance
    from airflow.sdk.definitions.context import Context
    from airflow.sdk.execution_time.context import AssetStateStoreAccessors
    from airflow.triggers.shared_stream import SharedStreamProducer


@dataclass
class StartTriggerArgs:
    """Arguments required to start task execution from the triggerer."""

    trigger_cls: str
    next_method: str
    trigger_kwargs: dict[str, Any] | None = None
    next_kwargs: dict[str, Any] | None = None
    timeout: timedelta | None = None


class BaseTrigger(ABC, Templater, LoggingMixin):
    """Base class for triggers passed by an operator to the triggerer."""

    trigger_queue_inherited_from_task: bool = True
    queue: str | None = None

    def __init__(self, **kwargs):
        super().__init__()
        _initialize_trigger(self)

    def _set_context(self, context):
        pass

    @property
    def task(self):
        """Return the assigned task when the task instance includes it."""
        return _task(self)

    @property
    def task_instance(self) -> TaskInstance | None:
        return _task_instance(self)

    @task_instance.setter
    def task_instance(self, value: TaskInstance | None) -> None:
        _set_task_instance(self, value)

    def render_template_fields(
        self, context: Context, jinja_env: jinja2.Environment | None = None
    ) -> None:
        """Render this trigger's configured template fields in place."""
        _render_template_fields(self, context, jinja_env)

    @abstractmethod
    def serialize(self) -> tuple[str, dict[str, Any]]:
        """Return the import path and keyword arguments needed to reconstruct this trigger."""
        raise NotImplementedError("Triggers must implement serialize()")

    @abstractmethod
    async def run(self) -> AsyncIterator[TriggerEvent]:
        """Yield events when this trigger's condition is met."""
        raise NotImplementedError("Triggers must implement run()")
        yield

    async def cleanup(self) -> None:
        """Release resources whenever the trigger exits."""

    async def on_kill(self) -> None:
        """Cancel external work when a user explicitly kills the deferred task."""

    @staticmethod
    def repr(classpath: str, kwargs: dict[str, Any]):
        return _trigger_repr(classpath, kwargs)

    def __repr__(self) -> str:
        classpath, kwargs = self.serialize()
        return self.repr(classpath, kwargs)


class BaseEventTrigger(BaseTrigger):
    """Base class for triggers that schedule DAGs based on external events."""

    trigger_queue_inherited_from_task: bool = False

    def __init__(self, *, queue: str | None = None, **kwargs):
        super().__init__(**kwargs)
        self.asset_state_store: AssetStateStoreAccessors | None = None
        self.queue = queue

    @staticmethod
    def hash(classpath: str, kwargs: dict[str, Any]) -> int:
        """Return the hash of the classpath and canonical serialized trigger arguments."""
        return _event_trigger_hash(classpath, kwargs)

    def shared_stream_key(self) -> Hashable | None:
        """Return a deterministic stream key to opt in to sharing an underlying poll loop."""
        return None

    @classmethod
    async def open_shared_stream(cls, kwargs: dict[str, Any]) -> AsyncIterator[Any]:
        """Yield raw events from the shared stream for all subscribers."""
        raise NotImplementedError(
            f"{cls.__name__} declares a shared_stream_key but does not implement open_shared_stream"
        )
        yield

    @classmethod
    def create_shared_stream_producer(
        cls, kwargs: dict[str, Any]
    ) -> SharedStreamProducer:
        """Build the shared stream producer when using acknowledgement mode."""
        raise NotImplementedError(
            f"{cls.__name__} does not implement create_shared_stream_producer"
        )

    async def filter_shared_stream(
        self, shared_stream: AsyncIterator[Any]
    ) -> AsyncIterator[TriggerEvent]:
        """Convert the shared raw stream to events for this trigger."""
        raise NotImplementedError(
            f"{type(self).__name__} declares a shared_stream_key but does not implement filter_shared_stream"
        )
        yield


class TriggerEvent(BaseModel):
    """An event with a payload that can be serialized by Airflow."""

    payload: Any = None

    def __init__(self, payload, **kwargs):
        super().__init__(payload=payload, **kwargs)

    def __repr__(self) -> str:
        return _event_repr(self)


class BaseTaskEndEvent(TriggerEvent):
    """End the deferred task without resuming it on a worker."""

    task_instance_state: TaskInstanceState
    xcoms: dict[str, JsonValue] | None = None

    def __init__(self, *, xcoms: dict[str, JsonValue] | None = None, **kwargs) -> None:
        payload, state = _task_end_fields(self, kwargs)
        super().__init__(payload=payload, task_instance_state=state, **kwargs)
        self.xcoms = xcoms

    @model_serializer
    def ser_model(self) -> dict[str, Any]:
        return _serialize_task_end(self)


class TaskSuccessEvent(BaseTaskEndEvent):
    """End the task successfully."""

    task_instance_state: TaskInstanceState = TaskInstanceState.SUCCESS


class TaskFailedEvent(BaseTaskEndEvent):
    """End the task with failure."""

    task_instance_state: TaskInstanceState = TaskInstanceState.FAILED


class TaskSkippedEvent(BaseTaskEndEvent):
    """End the task in the skipped state."""

    task_instance_state: TaskInstanceState = TaskInstanceState.SKIPPED


DiscrimatedTriggerEvent = Annotated[
    Annotated[TriggerEvent, Tag("_event_")]
    | Annotated[TaskSuccessEvent, Tag(TaskInstanceState.SUCCESS)]
    | Annotated[TaskFailedEvent, Tag(TaskInstanceState.FAILED)]
    | Annotated[TaskSkippedEvent, Tag(TaskInstanceState.SKIPPED)],
    Discriminator(trigger_event_discriminator),
]
