import subprocess
import sys

import pytest


@pytest.mark.parametrize(
    "startup",
    [
        "import airflow.sdk",
        "from riir_airflow import _bootstrap\n_bootstrap.activate()",
    ],
)
def test_wait_policy_contract(startup):
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            startup
            + """

import pickle
from decimal import Decimal

import attrs
from airflow.sdk import (
    DayWindow,
    MinimumCount,
    RollupMapper,
    StartOfDayMapper,
    WaitForAll,
)
from airflow.sdk.definitions.partition_mappers import wait_policy
from airflow.sdk.definitions.partition_mappers.wait_policy import (
    MinimumCount as ModuleMinimumCount,
    WaitForAll as ModuleWaitForAll,
    WaitPolicy,
)

assert MinimumCount is ModuleMinimumCount is wait_policy.MinimumCount
assert WaitForAll is ModuleWaitForAll is wait_policy.WaitForAll
assert MinimumCount.__module__ == WaitForAll.__module__ == wait_policy.__name__

all_keys = WaitForAll()
assert isinstance(all_keys, WaitPolicy)
assert repr(all_keys) == "WaitForAll()"
assert all_keys == WaitForAll()
assert hash(all_keys) == hash(WaitForAll())
assert attrs.asdict(all_keys) == {}
assert pickle.loads(pickle.dumps(all_keys)) == all_keys

minimum = MinimumCount(n=-3)
assert isinstance(minimum, WaitPolicy)
assert minimum.n == -3
assert repr(minimum) == "MinimumCount(n=-3)"
assert minimum == MinimumCount(-3)
assert minimum != MinimumCount(3)
assert hash(minimum) == hash(MinimumCount(-3))
assert attrs.asdict(minimum) == {"n": -3}
assert attrs.evolve(minimum, n=3) == MinimumCount(3)
assert pickle.loads(pickle.dumps(minimum)) == minimum

try:
    minimum.n = 4
except attrs.exceptions.FrozenInstanceError:
    assert minimum.n == -3
else:
    raise AssertionError("MinimumCount must be frozen")

large = 2**100
for count in [large, -large, Decimal("1.5"), None]:
    assert MinimumCount(count).n is count

for zero in [0, False, 0.0, Decimal(0)]:
    try:
        MinimumCount(zero)
    except ValueError as error:
        assert str(error) == (
            "MinimumCount(0) is degenerate: n=0 would always fire, even on empty windows. "
            "Use WaitForAll() to require every key, or MinimumCount(n) with n != 0."
        )
    else:
        raise AssertionError(f"accepted zero count {zero!r}")

mapper = StartOfDayMapper()
window = DayWindow()
default_rollup = RollupMapper(upstream_mapper=mapper, window=window)
assert type(default_rollup.wait_policy) is WaitForAll
explicit_rollup = RollupMapper(upstream_mapper=mapper, window=window, wait_policy=minimum)
assert explicit_rollup.wait_policy is minimum
""",
        ],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
