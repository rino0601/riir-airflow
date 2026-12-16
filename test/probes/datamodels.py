import json
import pickle
import sys
from enum import Enum
from pathlib import Path
from typing import get_args

import pytest

if sys.argv[1] == "riir":
    from riir_airflow import _bootstrap
    from riir_airflow import datamodels as models

    _bootstrap.activate()
else:
    from airflow.sdk.api.datamodels import _generated as models

from airflow import __version__
from airflow.providers.standard.operators.bash import BashOperator
from airflow.sdk import DAG, TaskGroup, types

assert __version__ == "3.4.0"
assert models.API_VERSION == "2026-10-30"
result = {"version": models.API_VERSION}
for name in (
    "ConnectionTestState",
    "DagRunState",
    "DagRunType",
    "IntermediateTIState",
    "TaskInstanceState",
    "TerminalStateNonSuccess",
    "TerminalTIState",
    "WeightRule",
    "TriggerRule",
    "DagAttributeTypes",
):
    cls = getattr(models, name)
    assert issubclass(cls, str) and issubclass(cls, Enum)
    result[name] = []
    for key, member in cls.__members__.items():
        assert cls(member.value) is cls[key] is member
        assert pickle.loads(pickle.dumps(member)) is member
        assert json.loads(json.dumps(member)) == member.value
        result[name].append((key, member.value, str(member), repr(member)))
    with pytest.raises(ValueError):
        cls("unknown")

assert get_args(types.WeightRuleParam) == (
    str,
    models.WeightRule,
    types.WeightRuleProtocol,
)
assert DAG("manual", allowed_run_types=models.DagRunType.MANUAL).allowed_run_types == {
    "manual"
}
with DAG("mapped", schedule="@daily", allowed_run_types=["scheduled", "manual"]) as dag:
    with TaskGroup("group") as group:
        mapped = BashOperator.partial(
            task_id="bash", weight_rule=models.WeightRule.ABSOLUTE
        ).expand(bash_command=["true", "false"])
assert all(isinstance(kind, models.DagRunType) for kind in dag.allowed_run_types)
result["allowed"] = sorted(dag.allowed_run_types)
kind, task_id = mapped.serialize_for_task_group()
assert kind is models.DagAttributeTypes.OP
result["operator"] = (kind, task_id)
kind, payload = group.serialize_for_task_group()
assert kind is models.DagAttributeTypes.TASK_GROUP
result["group"] = (kind, payload["children"])
Path(sys.argv[2]).write_text(json.dumps(result, sort_keys=True))
