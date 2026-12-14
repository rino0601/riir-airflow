import subprocess
import sys

import pytest


@pytest.mark.parametrize("startup", ["upstream", "riir", "preloaded", "base_preloaded"])
def test_partition_mapper_contract(startup):
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            f"startup = {startup!r}\n"
            + """
import pickle
from inspect import Parameter, signature

import attrs
import pytest

if startup == "preloaded":
    from airflow.sdk import ChainMapper as ExistingChainMapper
    from airflow.sdk import IdentityMapper as ExistingIdentityMapper
    from airflow.sdk import RollupMapper as ExistingRollupMapper
    from airflow.serialization.serialized_objects import DagSerialization

if startup == "base_preloaded":
    from airflow.sdk.definitions.partition_mappers.base import PartitionMapper as ExistingPartitionMapper

if startup != "upstream":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

from airflow.sdk import (
    DAG,
    AllowedKeyMapper,
    Asset,
    ChainMapper,
    DayWindow,
    FixedKeyMapper,
    IdentityMapper,
    MinimumCount,
    PartitionedAssetTimetable,
    PartitionMapper,
    RollupMapper,
    SegmentWindow,
    WaitForAll,
)
from airflow.sdk.definitions.partition_mappers import base, chain, identity
from airflow.serialization.serialized_objects import DagSerialization

assert PartitionMapper is base.PartitionMapper
assert RollupMapper is base.RollupMapper
assert IdentityMapper is identity.IdentityMapper
assert ChainMapper is chain.ChainMapper
assert chain.PartitionMapper is PartitionMapper
assert identity.PartitionMapper is PartitionMapper
if startup == "base_preloaded":
    assert PartitionMapper is ExistingPartitionMapper
assert base.WaitForAll is WaitForAll
assert PartitionMapper.__module__ == RollupMapper.__module__ == base.__name__
if startup == "preloaded":
    assert RollupMapper is ExistingRollupMapper
    assert IdentityMapper is ExistingIdentityMapper
    assert ChainMapper is ExistingChainMapper

assert all(p.kind == Parameter.KEYWORD_ONLY for p in signature(RollupMapper).parameters.values())
assert PartitionMapper.expected_decoded_type is str
assert PartitionMapper.is_rollup is False
assert PartitionMapper().max_downstream_keys is None
class Key(str):
    pass

key = Key("서울/2026-12-03")
identity_mapper = IdentityMapper(max_downstream_keys=2)
assert identity_mapper.to_downstream(key=key) is key
assert identity_mapper.to_downstream("") == ""
assert pickle.loads(pickle.dumps(identity_mapper)) == identity_mapper
assert issubclass(IdentityMapper, PartitionMapper)
assert issubclass(ChainMapper, PartitionMapper)
first = FixedKeyMapper("normalized")
second = AllowedKeyMapper(["normalized"])
third = IdentityMapper()
nested = ChainMapper(first, second)
composed = ChainMapper(nested, third, IdentityMapper(), max_downstream_keys=2)
assert nested.max_downstream_keys is None
assert nested.mappers[0] is first
assert nested.mappers[1] is second
assert composed.mappers[0] is nested
assert composed.mappers[1] is third
assert composed.mappers == [nested, third, IdentityMapper()]
assert composed.max_downstream_keys == 2
assert pickle.loads(pickle.dumps(composed)) == composed
another = ChainMapper(first, second)
another.mappers.append(third)
assert nested.mappers == [first, second]
with pytest.raises(TypeError):
    ChainMapper(first)
with pytest.raises(TypeError):
    ChainMapper(mapper0=first, mapper1=second)
with pytest.raises(ValueError, match="max_downstream_keys must be a positive integer"):
    ChainMapper(first, second, max_downstream_keys=0)

chain_dag = DAG(
    "mapper_chain",
    schedule=PartitionedAssetTimetable(
        assets=Asset.ref(name="source"),
        default_partition_mapper=composed,
    ),
)
loaded_chain = DagSerialization.deserialize_dag(DagSerialization.serialize_dag(chain_dag))
scheduler_mapper = loaded_chain.timetable.default_partition_mapper
assert scheduler_mapper.max_downstream_keys == 2
assert scheduler_mapper.to_downstream("raw") == "normalized"

class Limit(int):
    pass

for limit in (True, Limit(2), 2**100):
    assert PartitionMapper(max_downstream_keys=limit).max_downstream_keys is limit

for limit in (False, 0, -1, 1.0, "1"):
    message = f"max_downstream_keys must be a positive integer or None, got {limit!r}"
    with pytest.raises(ValueError) as construction:
        PartitionMapper(max_downstream_keys=limit)
    assert str(construction.value) == message
    with pytest.raises(ValueError) as assignment:
        PartitionMapper().max_downstream_keys = limit
    assert str(assignment.value) == message

@attrs.define
class PrefixMapper(PartitionMapper):
    prefix: str

    def to_downstream(self, key):
        return self.prefix + key

custom = PrefixMapper("region_", max_downstream_keys=4)
assert custom.to_downstream("eu") == "region_eu"
assert pickle.loads(pickle.dumps(custom)) == custom

window = SegmentWindow(["eu", "us"])
rollup = RollupMapper(upstream_mapper=IdentityMapper(), window=window, max_downstream_keys=3)
assert rollup.is_rollup is True
assert type(rollup.wait_policy) is WaitForAll
assert pickle.loads(pickle.dumps(rollup)) == rollup
policy = MinimumCount(1)
rollup = attrs.evolve(rollup, wait_policy=policy)
assert rollup.wait_policy is policy
with pytest.raises(TypeError) as mismatch:
    RollupMapper(upstream_mapper=custom, window=DayWindow())
assert str(mismatch.value) == (
    "DayWindow expects decoded values of type 'datetime', but PrefixMapper decodes to 'str'. "
    "Pair a window and an upstream mapper whose 'expected_decoded_type' match."
)

dag = DAG(
    "mapper_rollup",
    schedule=PartitionedAssetTimetable(
        assets=Asset.ref(name="source"),
        default_partition_mapper=rollup,
    ),
)
loaded = DagSerialization.deserialize_dag(DagSerialization.serialize_dag(dag))
mapper = loaded.timetable.default_partition_mapper
assert mapper.is_rollup is True
assert mapper.upstream_mapper.max_downstream_keys is None
assert mapper.upstream_mapper.to_downstream(key) is key
assert mapper.max_downstream_keys == 3
assert mapper.window.serialize() == {"segments": ["eu", "us"]}
assert mapper.wait_policy.n == 1
""",
        ],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
