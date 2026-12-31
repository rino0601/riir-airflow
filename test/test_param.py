import subprocess
import sys
from textwrap import dedent

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir"])
def test_parameter_contract(tmp_path, mode):
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            dedent("""
                import copy
                import os
                import pickle
                import sys
                from types import SimpleNamespace

                import pytest

                mode = sys.argv[1]
                if mode != "airflow":
                    from riir_airflow import _bootstrap

                    _bootstrap.activate()

                from airflow.sdk import DAG, Param, task
                from airflow.sdk.definitions.param import DagParam, ParamsDict, process_params
                from airflow.sdk.exceptions import ParamValidationError

                from airflow.sdk.definitions import param

                assert Param is param.Param

                value = Param(1, "count", type="integer", source="dag")
                assert value.resolve(2) == 2
                assert value.resolve("wrong", suppress_exception=True) is None
                assert value.resolve() == 2
                assert Param().dump()["value"] is None
                assert not Param().has_value
                with pytest.raises(ParamValidationError):
                    Param().resolve()
                with pytest.raises(ParamValidationError):
                    value.resolve(object(), suppress_exception=True)
                assert Param("invalid", format="date").resolve(suppress_exception=True) is None
                assert Param("12:34:56", format="time").resolve() == "12:34:56"
                assert Param("bad", format="date-time").resolve() == "bad"
                assert Param("a@b", format="email").resolve() == "a@b"
                with pytest.raises(ParamValidationError):
                    Param("bad", format="email").resolve()
                for draft in ("04", "06", "07"):
                    schema = {
                        "$schema": f"http://json-schema.org/draft-{draft}/schema#",
                        "definitions": {"positive": {"minimum": 1}},
                        "items": {"$ref": "#/definitions/positive"},
                    }
                    with pytest.raises(ParamValidationError):
                        Param("bad", schema={"$schema": schema["$schema"], "format": "uuid"}).resolve()
                    numbers = Param([1], schema=schema)
                    assert numbers.resolve([0], suppress_exception=True) is None
                    assert numbers.resolve() == [1]
                for draft in ("2019-09", "2020-12"):
                    schema = {
                        "$schema": f"https://json-schema.org/draft/{draft}/schema",
                        "$defs": {"count": {"type": "integer"}},
                        "properties": {"count": {"$ref": "#/$defs/count"}},
                        "unevaluatedProperties": False,
                    }
                    data = {"count": 2**80}
                    assert Param(data, schema=schema).resolve() is data
                    with pytest.raises(ParamValidationError):
                        Param({"other": 1}, schema=schema).resolve()
                nan, inf = float("nan"), float("inf")
                assert Param(nan, type="number", maximum=-1).resolve() is nan
                assert Param(inf, minimum=5).resolve() is inf
                assert Param(-inf, minimum=0).resolve(suppress_exception=True) is None
                assert Param(inf, type="integer").resolve(suppress_exception=True) is None
                assert Param(1, minimum=-inf, maximum=inf).resolve() == 1
                assert Param(-1, minimum=nan).resolve() == -1
                assert Param(inf, exclusiveMaximum=inf).resolve(suppress_exception=True) is None
                assert Param(1, minimum=inf).resolve(suppress_exception=True) is None
                for keyword in ("enum", "const"):
                    other = float("nan")
                    schema = {keyword: [other] if keyword == "enum" else other}
                    assert Param(nan, schema=schema).resolve(suppress_exception=True) is None
                    assert Param(other, schema=schema).resolve() is other
                distinct = [nan, float("nan")]
                assert Param(distinct, uniqueItems=True).resolve() is distinct
                assert Param([nan, nan], uniqueItems=True).resolve(suppress_exception=True) is None
                nested = {"Infinity": [nan, inf, -inf]}
                assert Param(nested, properties={"Infinity": {"items": {"type": "number"}}}).resolve() is nested
                if mode == "riir":
                    for malformed in (
                        {"type": "typo"},
                        {"$ref": "#/missing"},
                        {"$ref": "https://example.invalid/schema"},
                        {"$schema": "http://json-schema.org/draft-03/schema#"},
                    ):
                        for suppress in (True, False):
                            with pytest.raises(ValueError):
                                Param(1, schema=malformed).resolve(suppress_exception=suppress)
                restored = Param.deserialize(value.serialize(), 1)
                assert restored.dump() == value.dump()
                assert pickle.loads(pickle.dumps(restored)).dump() == value.dump()
                with pytest.raises(TypeError):
                    Param.deserialize(value.serialize(), 2)

                mapping = ParamsDict({"count": value, "name": Param("a", source="task")})
                assert mapping.get_param("count") is value
                assert list(mapping.items())[0] == ("count", value)
                other = ParamsDict()
                other.update(mapping)
                assert other.get_param("count") is value
                assert copy.copy(mapping).get_param("count") is value
                assert copy.deepcopy(mapping).get_param("count") is not value
                with pytest.raises(ParamValidationError):
                    mapping["count"] = "wrong"
                assert mapping.validate() == {"count": 2, "name": "a"}
                assert ParamsDict.deserialize(mapping.serialize(), 1) == mapping
                assert ParamsDict.filter_params_by_source(mapping, "task").dump() == {"name": "a"}

                with DAG("param_contract", schedule=None, params={"count": value}) as dag:
                    reference = dag.param("reference", "default")

                    @task(params={"count": Param(3, type="integer")})
                    def run(ref):
                        return ref

                    run(reference)

                assert isinstance(reference, DagParam)
                assert isinstance(dag.params, ParamsDict)
                assert reference.resolve({"dag_run": SimpleNamespace(conf={"reference": "run"})}) == "run"
                assert reference.resolve({"params": {"reference": "context"}}) == "default"
                assert DagParam(dag, "count").resolve({"params": {"count": 7}}) == 7
                with pytest.raises(RuntimeError):
                    DagParam(dag, "missing").resolve({})
                assert DagParam.deserialize(reference.serialize(), {dag.dag_id: dag}).resolve({}) == "default"

                from airflow.sdk import XComArg, task_group

                with DAG("mapped_references", schedule=None):
                    @task_group
                    def consume(item):
                        assert list(XComArg.iter_xcom_references(item)) == [
                            (source.operator, "return_value")
                        ]

                    source = run([1, 2])
                    consume.expand(item=source)

                from airflow.serialization.serialized_objects import DagSerialization

                required = DAG("required", schedule=None, params={"name": Param(type="string")})
                restored = DagSerialization.from_dict(DagSerialization.to_dict(required))
                assert restored.params.dump() == {"name": None}

                restored_dag = DagSerialization.from_dict(DagSerialization.to_dict(dag))
                assert restored_dag.params["count"] == 2
                assert restored_dag.params["reference"] == "default"
                assert restored_dag.get_task("run").params["count"] == 3

                operator = dag.get_task("run")
                os.environ["AIRFLOW__CORE__DAG_RUN_CONF_OVERRIDES_PARAMS"] = "False"
                assert process_params(dag, operator, {"count": 4}, suppress_exception=False) == {
                    "count": 3, "reference": "default",
                }
                os.environ["AIRFLOW__CORE__DAG_RUN_CONF_OVERRIDES_PARAMS"] = "True"
                assert process_params(dag, operator, {"count": 4}, suppress_exception=False) == {
                    "count": 4, "reference": "default",
                }
                with pytest.raises(ParamValidationError):
                    process_params(dag, operator, {"count": "wrong"}, suppress_exception=False)
                """),
            mode,
        ],
        cwd=tmp_path,
        capture_output=True,
        text=True,
        timeout=60,
    )
    assert result.returncode == 0, result.stdout + result.stderr


def test_task_references_without_sdk_mixins(tmp_path, isolated_airflow):
    isolated_airflow("sdk/definitions/_internal/mixins.py")
    subprocess.run(
        [
            sys.executable,
            "-c",
            dedent("""
                from riir_airflow._bootstrap import activate

                activate()
                from airflow.sdk import DAG, Param, BaseOperator

                with DAG("references", schedule=None) as dag:
                    value = dag.param("count", 3)
                    first = BaseOperator(task_id="first")
                    first.output >> BaseOperator(task_id="second")

                assert value.resolve({}) == 3
                assert not Param().has_value
                assert Param(False).resolve() is False
                assert dag.get_task("second").upstream_task_ids == {"first"}
            """),
        ],
        cwd=tmp_path,
        check=True,
        timeout=60,
    )
