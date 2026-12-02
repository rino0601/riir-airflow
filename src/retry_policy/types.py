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
"""
Pluggable retry policies for Airflow tasks.

A ``retry_policy`` parameter on any task or operator evaluates the actual
exception at failure time and returns a :class:`RetryDecision` that can
override the retry/fail decision and the retry delay, or reschedule the task
without using a retry.
"""

from __future__ import annotations

import abc
import logging
from dataclasses import dataclass, field
from datetime import timedelta
from enum import Enum
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from collections.abc import Sequence

    from airflow.sdk.definitions.context import Context

log = logging.getLogger(__name__)

__all__ = [
    "ChainRetryPolicy",
    "ExceptionRetryPolicy",
    "RetryAction",
    "RetryDecision",
    "RetryPolicy",
    "RetryRule",
]


class RetryAction(Enum):
    """What should happen after a failure."""

    RETRY = "retry"
    """Retry the task.

    The retry is still subject to the task's ``retries`` count -- the policy
    can fail a task earlier but cannot extend past the configured maximum.
    When all retries are exhausted, RETRY fails the task like DEFAULT does,
    but still records the policy's reason; DEFAULT records none.
    """

    FAIL = "fail"
    """Fail immediately, skip remaining retries."""

    DEFAULT = "default"
    """Fall through to standard retry logic."""

    RESCHEDULE = "reschedule"
    """Run the task again later without using a retry.

    For a failure caused by a system outside Airflow that the task drives not being ready
    yet, such as a cluster with no free capacity or a full resource quota. The task goes to
    ``up_for_reschedule``: the try number and ``retries`` are untouched, and
    ``on_retry_callback`` does not fire.

    A reschedule must be bounded by ``max_reschedules``, ``reschedule_timeout``, or both.
    Once a bound is reached, the failure goes through the standard retry logic instead.
    """


@dataclass(frozen=True)
class RetryDecision:
    """The result of evaluating a :class:`RetryPolicy`."""

    action: RetryAction = RetryAction.DEFAULT
    retry_delay: timedelta | None = None
    """Override delay for this specific retry or reschedule.  ``None`` uses the task's ``retry_delay``."""
    reason: str | None = None
    """Human-readable reason, logged and stored on the task instance."""
    max_reschedules: int | None = None
    """For RESCHEDULE: how many reschedules of this try, from any cause, before the standard retry logic applies."""
    reschedule_timeout: timedelta | None = None
    """For RESCHEDULE: how long after this try's first reschedule the standard retry logic applies instead."""

    def __post_init__(self) -> None:
        _validate_bounds(self)

    @classmethod
    def fail(cls, reason: str | None = None) -> RetryDecision:
        """Don't retry.  Mark as failed."""
        return cls(action=RetryAction.FAIL, reason=reason)

    @classmethod
    def retry(
        cls, delay: timedelta | None = None, reason: str | None = None
    ) -> RetryDecision:
        """Retry, optionally with a custom delay."""
        return cls(action=RetryAction.RETRY, retry_delay=delay, reason=reason)

    @classmethod
    def reschedule(
        cls,
        delay: timedelta | None = None,
        *,
        max_reschedules: int | None = None,
        reschedule_timeout: timedelta | None = None,
        reason: str | None = None,
    ) -> RetryDecision:
        """Run the task again after *delay* without using a retry, within the given bounds."""
        return cls(
            action=RetryAction.RESCHEDULE,
            retry_delay=delay,
            reason=reason,
            max_reschedules=max_reschedules,
            reschedule_timeout=reschedule_timeout,
        )

    @classmethod
    def default(cls) -> RetryDecision:
        """Use the task's standard retry behaviour."""
        return cls(action=RetryAction.DEFAULT)


class RetryPolicy(abc.ABC):
    """
    Base class for retry policies.

    Subclass this for custom retry logic.  The :meth:`evaluate` method runs
    in the **task worker process** and has full access to the exception object.
    The scheduler never calls this; it only sees the resulting state and
    optional delay override.
    """

    @abc.abstractmethod
    def evaluate(
        self,
        exception: BaseException,
        try_number: int,
        max_tries: int,
        context: Context | None = None,
    ) -> RetryDecision:
        """
        Decide whether and how to retry given the failure.

        .. note::
           ``AirflowFailException`` and ``AirflowSensorTimeout`` always fail
           the task immediately.  The retry policy is never consulted for
           these exceptions.

        :param exception: The exception that caused the task failure.
        :param try_number: Current try number (1-based).
        :param max_tries: Maximum tries configured on the task.
        :param context: Airflow task context (may be ``None``).
        """

    def serialize(self) -> dict[str, Any]:
        """
        Serialize this policy for DAG serialization.

        Must return a JSON-serializable dict.  The default implementation
        raises :class:`NotImplementedError`; policies whose configuration is plain
        data, like :class:`ExceptionRetryPolicy`, provide their own implementation.
        Nothing in Airflow calls this: a Dag's ``retry_policy`` is re-created by
        parsing the Dag file on the worker.
        """
        return _unsupported_serialize(self)

    @classmethod
    def deserialize(cls, data: dict[str, Any]) -> RetryPolicy:
        """Deserialize from a JSON dict produced by :meth:`serialize`."""
        raise NotImplementedError


ExceptionSpec = type[BaseException] | str
"""A single exception class or dotted import path string."""


@dataclass
class RetryRule:
    """
    A single exception-to-behaviour mapping.

    :param exception: Exception class, dotted import path string, or a
        **list** of either.  When a list is provided, the rule matches if
        the exception matches *any* entry in the list.

        .. code-block:: python

            # Single exception
            RetryRule(exception=ConnectionError, action=RetryAction.RETRY)

            # Multiple exceptions sharing the same behaviour
            RetryRule(
                exception=[ConnectionError, TimeoutError, "requests.exceptions.HTTPError"],
                action=RetryAction.RETRY,
                retry_delay=timedelta(seconds=30),
            )

    :param action: What to do when this rule matches.
    :param retry_delay: Override the retry delay for this specific error.
        For RESCHEDULE, the delay before the task runs again.
    :param reason: Human-readable reason logged with the decision.
    :param match_subclasses: When ``True`` (default), uses ``isinstance``
        for matching.  When ``False``, only exact type matches count.
    :param max_reschedules: For RESCHEDULE, how many times a try may be
        rescheduled before the standard retry logic applies.  Every reschedule
        of the try counts, including a sensor's pokes.
    :param reschedule_timeout: For RESCHEDULE, how long after the try's first
        reschedule the standard retry logic applies instead.  A RESCHEDULE
        rule needs ``max_reschedules``, ``reschedule_timeout``, or both.
    """

    exception: ExceptionSpec | list[ExceptionSpec]
    action: RetryAction = RetryAction.RETRY
    retry_delay: timedelta | None = None
    reason: str | None = None
    match_subclasses: bool = True
    max_reschedules: int | None = None
    reschedule_timeout: timedelta | None = None

    def __post_init__(self) -> None:
        _init_rule(self)

    @property
    def exception_path(self) -> str:
        """Dotted import path(s) of the exception class(es)."""
        return _exception_path(self)

    def matches(self, exc: BaseException) -> bool:
        """Return ``True`` if *exc* matches any exception in this rule."""
        return _matches(self, exc)

    _resolved_classes: list[type[BaseException]] | None | object = field(
        default=object, init=False, repr=False, compare=False
    )

    def serialize(self) -> dict[str, Any]:
        return _serialize_rule(self)

    @classmethod
    def deserialize(cls, data: dict[str, Any]) -> RetryRule:
        return _deserialize_rule(cls, data)


class ExceptionRetryPolicy(RetryPolicy):
    """
    Declarative exception-to-behaviour mapping.

    Rules are evaluated in order; the first matching rule wins.
    If no rule matches, the *default* action applies.

    Example::

        retry_policy = ExceptionRetryPolicy(
            rules=[
                RetryRule(
                    exception="requests.exceptions.HTTPError",
                    action=RetryAction.RETRY,
                    retry_delay=timedelta(minutes=5),
                    reason="Likely rate limit, backing off",
                ),
                RetryRule(
                    exception="google.auth.exceptions.RefreshError",
                    action=RetryAction.FAIL,
                    reason="Auth failure, not retryable",
                ),
            ],
        )
    """

    def __init__(
        self,
        rules: list[RetryRule],
        default: RetryAction = RetryAction.DEFAULT,
    ) -> None:
        _init_exception_policy(self, rules, default)

    def evaluate(
        self,
        exception: BaseException,
        try_number: int,
        max_tries: int,
        context: Context | None = None,
    ) -> RetryDecision:
        return _evaluate_exception_policy(self, exception)

    def serialize(self) -> dict[str, Any]:
        return _serialize_exception_policy(self)

    @classmethod
    def deserialize(cls, data: dict[str, Any]) -> ExceptionRetryPolicy:
        return _deserialize_exception_policy(cls, data)


class ChainRetryPolicy(RetryPolicy):
    """
    Consult policies in order; the first decision other than DEFAULT wins.

    Every policy sees the original task exception. A policy that returns DEFAULT has nothing
    to add, whatever reason it attached, and the next one is asked. When every policy returns
    DEFAULT the chain does too, and the task's own ``retries`` and ``retry_delay`` apply.

    This makes the order of a fallback explicit and lets any policies compose, including ones
    from different packages::

        retry_policy = ChainRetryPolicy(
            [
                # Known failures first, so no model call is spent on them.
                ExceptionRetryPolicy(rules=[RetryRule(exception=PermissionError, action=RetryAction.FAIL)]),
                # A policy that consults a model (airflow.providers.common.ai.policies.retry).
                LLMRetryPolicy(llm_conn_id="pydanticai_default"),
                # The floor when the model is unreachable.
                ExceptionRetryPolicy(
                    rules=[RetryRule(exception=ConnectionError, retry_delay=timedelta(seconds=30))]
                ),
            ]
        )

    A policy that raises an ordinary exception, or returns something other than a
    :class:`RetryDecision`, is logged and treated as DEFAULT. ``BaseException`` propagates.

    The winning decision's reason names the policy that decided, then what every earlier policy
    said: ``HTTPStatusRetryPolicy: HTTP 404 (after ExceptionRetryPolicy: no decision)``. The
    worker stores it as ``retry_reason`` on a RETRY or a FAIL, and on a RESCHEDULE past its
    bound; it logs it on a RESCHEDULE that goes ahead or when no policy decided.

    :param policies: The policies to consult, in order. At least one.
    """

    def __init__(self, policies: Sequence[RetryPolicy]) -> None:
        _init_chain(self, policies)

    def evaluate(
        self,
        exception: BaseException,
        try_number: int,
        max_tries: int,
        context: Context | None = None,
    ) -> RetryDecision:
        return _evaluate_chain(self, exception, try_number, max_tries, context)
