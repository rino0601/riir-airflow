import inspect
import multiprocessing
import os
import warnings

import pytest

if os.environ.get("XCOM_ARG_PROBE_NATIVE") == "True":
    import riir_airflow.scheduler  # noqa: F401

from airflow.providers.standard.operators.empty import EmptyOperator
from airflow.sdk import DAG, XComArg, get_current_context, task
from airflow.sdk.definitions.xcom_arg import XComArg as DefinedXComArg
from airflow.sdk.exceptions import XComNotFound
from airflow.utils.deprecation_tools import DeprecatedImportWarning

with warnings.catch_warnings():
    warnings.simplefilter("ignore", DeprecatedImportWarning)
    from airflow.models.xcom_arg import XComArg as LegacyXComArg

NATIVE = os.environ.get("XCOM_ARG_PROBE_NATIVE") == "True"
assert XComArg is DefinedXComArg is LegacyXComArg
assert inspect.isbuiltin(XComArg.iter_xcom_references) == NATIVE


def increment(value):
    return value + 1


def double(value):
    return 2 * value


with DAG("xcom_arg_probe", schedule=None) as dag:

    @task
    def numbers():
        return [1, 2, 3]

    @task
    def letters():
        return ["a", "b"]

    @task(multiple_outputs=True)
    def keyed():
        return {"name": "probe"}

    @task
    def expand_value(value):
        return value * 10

    @task
    def verify(payload):
        assert inspect.isbuiltin(XComArg.iter_xcom_references) == NATIVE
        mapped = payload["mapped"]
        assert list(payload["transformed"]) == [4, 6, 8]
        assert list(payload["short_zip"]) == [(1, "a"), (2, "b")]
        assert list(payload["long_zip"]) == [(1, "a"), (2, "b"), (3, None)]
        assert list(payload["concat"]) == [1, 2, 3, "a", "b", 1, 2, 3]
        assert payload["concat"][-1] == 3
        assert list(mapped) == [10, 20, 30]
        assert payload["name"] == "probe"
        assert payload["missing_multiple_output"] is None

        context = get_current_context()
        missing = XComArg(context["dag"].get_task("numbers"), "missing")
        with pytest.raises(XComNotFound, match="missing"):
            missing.resolve(context)

    assert next(XComArg.iter_xcom_references(dag.param("example", 1)), None) is None

    first = numbers()
    second = letters()
    outputs = keyed()
    expanded = expand_value.expand(value=first)
    checked = verify(
        {
            "transformed": first.map(increment).map(double),
            "short_zip": first.zip(second),
            "long_zip": first.zip(second, fillvalue=None),
            "concat": first.concat(second).concat(first),
            "name": outputs["name"],
            "missing_multiple_output": outputs["missing"],
            "mapped": expanded,
        }
    )
    assert checked.operator.upstream_task_ids == {
        "numbers",
        "letters",
        "keyed",
        "expand_value",
    }
    assert first == XComArg(first.operator)
    assert str(outputs["name"]) == (
        "{{ task_instance.xcom_pull(task_ids='keyed', "
        "dag_id='xcom_arg_probe', key='name') }}"
    )
    with pytest.raises(ValueError, match="str lookup"):
        first[0]
    with pytest.raises(TypeError, match="not iterable"):
        iter(first)
    with pytest.raises(ValueError, match="non-return XCom"):
        outputs["name"].map(increment)
    with pytest.raises(ValueError, match="plain function"):
        first.map(numbers)

    start = EmptyOperator(task_id="start")
    finish = EmptyOperator(task_id="finish")
    start >> first >> finish
    assert start.downstream_task_ids == {"numbers"}
    assert finish.upstream_task_ids == {"numbers"}


if __name__ == "__main__":
    multiprocessing.set_start_method("spawn")
    result = dag.test(use_executor=True)
    assert result.state == "success", result.state
