import subprocess
import sys

import pytest


@pytest.mark.parametrize(
    "startup",
    [
        "",
        "from riir_airflow import _bootstrap\n_bootstrap.activate()",
        """
from airflow.sdk import RetryAction as upstream_action
from airflow.sdk.definitions import retry_policy as upstream_module

from riir_airflow import _bootstrap

_bootstrap.activate()

from airflow.sdk import RetryAction
from airflow.sdk.definitions import retry_policy

assert retry_policy is not upstream_module
assert RetryAction is not upstream_action
""",
    ],
    ids=["upstream", "riir", "cached-sdk"],
)
def test_retry_policy_contract(startup):
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            startup
            + """

import json
import pickle
from dataclasses import FrozenInstanceError, fields, replace
from datetime import timedelta
from inspect import signature

import pytest
from airflow import sdk
from airflow.providers.common.compat import sdk as compat
from airflow.sdk.definitions import retry_policy

for name in (
    "ChainRetryPolicy", "ExceptionRetryPolicy", "RetryAction",
    "RetryDecision", "RetryPolicy", "RetryRule",
):
    assert getattr(sdk, name) is getattr(compat, name) is getattr(retry_policy, name)

from airflow.sdk import (
    DAG, BaseOperator, ChainRetryPolicy, ExceptionRetryPolicy, RetryAction,
    RetryDecision, RetryPolicy, RetryRule,
)

delay = timedelta(seconds=1.5)
timeout = timedelta(minutes=2)
assert RetryDecision.default() == RetryDecision()
assert RetryDecision.fail("done") == RetryDecision(RetryAction.FAIL, reason="done")
assert RetryDecision.retry(delay).retry_delay == delay
assert [field.name for field in fields(RetryDecision)] == [
    "action", "retry_delay", "reason", "max_reschedules", "reschedule_timeout"
]
assert replace(RetryDecision.retry(delay), reason="updated") == RetryDecision.retry(delay, "updated")
assert pickle.loads(pickle.dumps(RetryAction.RESCHEDULE)) is RetryAction.RESCHEDULE

class CustomDecision(RetryDecision):
    pass

assert type(CustomDecision.fail("custom")) is CustomDecision
with pytest.raises(FrozenInstanceError):
    RetryDecision().reason = "cannot change"
with pytest.raises(TypeError):
    RetryPolicy()
with pytest.raises(ValueError, match="needs max_reschedules"):
    RetryDecision.reschedule()
with pytest.raises(ValueError, match="must be at least 1"):
    RetryDecision.reschedule(max_reschedules=0)
with pytest.raises(ValueError, match="must be positive"):
    RetryDecision.reschedule(reschedule_timeout=timedelta(0))
with pytest.raises(ValueError, match="only apply"):
    RetryRule(ValueError, reschedule_timeout=timeout)
with pytest.raises(ValueError, match="dotted import path"):
    RetryRule("ValueError")
with pytest.raises(ValueError, match="default cannot be RESCHEDULE"):
    ExceptionRetryPolicy([], default=RetryAction.RESCHEDULE)
assert signature(ExceptionRetryPolicy).parameters["default"].default is RetryAction.DEFAULT

exact = RetryRule(ValueError, action=RetryAction.FAIL, match_subclasses=False)
rule = RetryRule(
    ["builtins.ValueError", TimeoutError, "missing_retry_policy_module.Error"],
    action=RetryAction.RESCHEDULE,
    retry_delay=delay,
    max_reschedules=2,
    reschedule_timeout=timeout,
)
assert rule.exception_path == (
    "builtins.ValueError,builtins.TimeoutError,missing_retry_policy_module.Error"
)
assert exact.matches(ValueError())
assert not exact.matches(UnicodeError())
assert rule.matches(UnicodeError())
assert not rule.matches(KeyError())
policy = ExceptionRetryPolicy([exact, rule])
assert policy.evaluate(ValueError(), 1, 3).action is RetryAction.FAIL
assert policy.evaluate(UnicodeError(), 1, 3) == RetryDecision.reschedule(
    delay, max_reschedules=2, reschedule_timeout=timeout, reason="Matched rule for UnicodeError"
)
assert policy.evaluate(KeyError(), 1, 3) == RetryDecision.default()
encoded = json.loads(json.dumps(policy.serialize()))
assert encoded["rules"][1] == {
    "exception": ["builtins.ValueError", "builtins.TimeoutError", "missing_retry_policy_module.Error"],
    "action": "reschedule",
    "match_subclasses": True,
    "retry_delay": 1.5,
    "max_reschedules": 2,
    "reschedule_timeout": 120.0,
}
assert ExceptionRetryPolicy.deserialize(encoded).evaluate(TimeoutError(), 1, 3) == (
    policy.evaluate(TimeoutError(), 1, 3)
)

class CustomPolicy(ExceptionRetryPolicy):
    pass

restored = CustomPolicy.deserialize(encoded)
assert type(restored) is CustomPolicy
assert restored.evaluate(exception=TimeoutError(), try_number=1, max_tries=3) == (
    policy.evaluate(TimeoutError(), 1, 3)
)
assert pickle.loads(pickle.dumps(policy)).evaluate(ValueError(), 1, 3) == (
    policy.evaluate(ValueError(), 1, 3)
)

class Abstain(compat.RetryPolicy):
    def evaluate(self, **kwargs):
        assert kwargs["try_number"] == 1 and kwargs["max_tries"] == 3
        assert kwargs["context"] == {"key": "value"}
        return RetryDecision(reason="no match")

class Broken(RetryPolicy):
    def evaluate(self, **kwargs):
        raise RuntimeError("broken")

class Invalid(RetryPolicy):
    def evaluate(self, **kwargs):
        return None

class Interrupted(RetryPolicy):
    def evaluate(self, **kwargs):
        raise KeyboardInterrupt

with pytest.raises(TypeError, match="sequence"):
    ChainRetryPolicy(policy)
with pytest.raises(ValueError, match="at least one"):
    ChainRetryPolicy([])
with pytest.raises(TypeError, match="must be a RetryPolicy"):
    ChainRetryPolicy([object()])
with pytest.raises(KeyboardInterrupt):
    ChainRetryPolicy([Interrupted(), policy]).evaluate(ValueError(), 1, 3)
with pytest.raises(NotImplementedError, match="Abstain must implement serialize"):
    Abstain().serialize()

chain = ChainRetryPolicy([Abstain(), Broken(), Invalid(), policy])
with DAG("retry_policy_contract", schedule=None):
    task = BaseOperator(task_id="retrying", retry_policy=chain)
assert task.retry_policy.evaluate(TimeoutError(), 1, 3, {"key": "value"}) == (
    RetryDecision.reschedule(
        delay, max_reschedules=2, reschedule_timeout=timeout,
        reason="ExceptionRetryPolicy: Matched rule for TimeoutError "
        "(after Abstain: no match; Broken: raised RuntimeError; Invalid: invalid decision)",
    )
)
assert ChainRetryPolicy([policy]).evaluate(KeyError(), 1, 3) == RetryDecision(
    reason="no policy decided (ExceptionRetryPolicy: no decision)"
)
""",
        ],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
