import os
import subprocess
import sys
from textwrap import dedent

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir", "sdk-first", "provider-first"])
def test_sdk_types_through_public_imports(tmp_path, mode):
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            dedent(
                """
                import copy
                import inspect
                import pickle
                import sys
                from collections import UserDict
                from typing import get_args, get_type_hints, is_protocol

                mode = sys.argv[1]
                if mode in {"sdk-first", "provider-first"}:
                    from airflow import sdk
                if mode == "provider-first":
                    from airflow.providers.common.compat.sdk import TaskInstanceKey as PreloadedKey
                    from airflow.sdk import TaskInstance as PreloadedTI

                if mode != "airflow":
                    from riir_airflow import _bootstrap

                    _bootstrap.activate()

                from airflow import sdk
                from airflow.providers.common.compat.sdk import TaskInstanceKey as ProviderKey
                from airflow.sdk import DAG, TaskInstance, types
                if mode in {"riir", "sdk-first"}:
                    from riir_airflow.datamodels import WeightRule
                else:
                    from airflow.sdk.api.datamodels._generated import WeightRule
                from airflow.sdk.bases.xcom import BaseXCom
                from airflow.sdk.definitions._internal.types import NOTSET
                from airflow.sdk.types import TaskInstanceKey

                assert types.__all__ == ["TaskInstance", "TaskInstanceKey"]
                assert types.TaskInstance is TaskInstance is sdk.TaskInstance
                assert types.TaskInstanceKey is TaskInstanceKey is ProviderKey
                if mode == "provider-first":
                    assert TaskInstanceKey is PreloadedKey
                    assert TaskInstance is PreloadedTI
                assert TaskInstanceKey.__module__ == "airflow.sdk.types"
                assert TaskInstance.__module__ == "airflow.sdk.types"
                assert DAG("sdk_types_test").dag_id == "sdk_types_test"

                key = TaskInstanceKey(dag_id="dag", task_id="task", run_id="run")
                assert key == ("dag", "task", "run", 1, -1)
                assert key.key is key
                assert key.primary == ("dag", "task", "run", -1)
                assert key._asdict() == dict(dag_id="dag", task_id="task", run_id="run",
                                            try_number=1, map_index=-1)
                assert key._field_defaults == {"try_number": 1, "map_index": -1}
                assert get_type_hints(TaskInstanceKey)["map_index"] is int
                assert hash(key) == hash(tuple(key))
                mapped = key._replace(map_index=3)
                retry = mapped.with_try_number(try_number=2)
                assert TaskInstanceKey.with_try_number(self=mapped, try_number=2) == retry
                assert get_type_hints(mapped.with_try_number) == {
                    "try_number": int, "return": TaskInstanceKey
                }
                assert type(retry) is TaskInstanceKey
                assert retry == ("dag", "task", "run", 2, 3)
                assert retry.primary == mapped.primary == ("dag", "task", "run", 3)
                assert mapped.try_number == 1
                restored = pickle.loads(pickle.dumps(retry))
                assert type(restored) is TaskInstanceKey and restored == retry
                assert copy.deepcopy(retry) == retry
                assert TaskInstanceKey.from_dict(UserDict(retry._asdict())) == retry

                class CustomKey(TaskInstanceKey):
                    pass

                assert type(CustomKey.from_dict(retry._asdict())) is CustomKey
                assert type(CustomKey(*retry).with_try_number(3)) is TaskInstanceKey
                try:
                    TaskInstanceKey.from_dict(dict(retry._asdict(), unknown=True))
                except TypeError:
                    pass
                else:
                    raise AssertionError("unexpected keyword accepted")

                for protocol in (
                    types.WeightRuleProtocol,
                    types.DagRunProtocol,
                    types.RuntimeTaskInstanceProtocol,
                    types.OutletEventAccessorProtocol,
                    types.OutletEventAccessorsProtocol,
                ):
                    assert is_protocol(protocol)
                assert not is_protocol(TaskInstance)
                assert get_args(types.WeightRuleParam) == (str, WeightRule, types.WeightRuleProtocol)
                pull = inspect.signature(TaskInstance.xcom_pull).parameters
                assert pull["key"].default == BaseXCom.XCOM_RETURN_KEY
                assert pull["map_indexes"].default is NOTSET
                assert pull["map_indexes"].kind is inspect.Parameter.KEYWORD_ONLY
                assert inspect.signature(TaskInstance.get_dagrun_state).parameters.keys() == {
                    "dag_id", "run_id"
                }
                ti = TaskInstance()
                assert "self" not in inspect.signature(ti.xcom_pull).parameters
                assert ti.xcom_pull(map_indexes=0) is None
                assert ti.get_dagrun_state("dag", "run") is None
                assert ti.log_url is None
                accessor = inspect.signature(types.OutletEventAccessorProtocol.__init__)
                assert accessor.parameters["key"].kind is inspect.Parameter.KEYWORD_ONLY
                assert accessor.parameters["partition_keys"].default is Ellipsis
                assert "consumed_asset_events" in types.DagRunProtocol.__annotations__
                assert "partition_keys" in types.OutletEventAccessorProtocol.__annotations__
                """
            ),
            mode,
        ],
        cwd=tmp_path,
        env={**os.environ, "AIRFLOW__CORE__PLUGINS_FOLDER": str(tmp_path / "plugins")},
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
