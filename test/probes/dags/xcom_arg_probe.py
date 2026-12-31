import multiprocessing
import os
import warnings

import pytest

if os.environ.get("XCOM_ARG_PROBE_NATIVE") == "True":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

from airflow.providers.standard.operators.empty import EmptyOperator
from airflow.providers.standard.operators.python import PythonOperator
from airflow.sdk import DAG, TaskGroup, XComArg, get_current_context, task
from airflow.sdk.definitions.xcom_arg import XComArg as DefinedXComArg
from airflow.sdk.exceptions import XComNotFound
from airflow.utils.deprecation_tools import DeprecatedImportWarning

with warnings.catch_warnings():
    warnings.simplefilter("ignore", DeprecatedImportWarning)
    from airflow.models.xcom_arg import XComArg as LegacyXComArg

assert XComArg is DefinedXComArg is LegacyXComArg


def increment(value):
    return value + 1


def double(value):
    return 2 * value


def mapped_options(value):
    operator = get_current_context()["task"]
    return [value, operator.retries, operator.owner]


with DAG("xcom_arg_probe", schedule=None) as dag:
    with TaskGroup("group", default_args={"retries": 3, "owner": "team"}):
        options = PythonOperator.partial(
            task_id="options", python_callable=mapped_options
        ).expand(op_args=[[1], [2]])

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
    def expand_value(value, label=None):
        return value * 10 if label is None else f"{label}:{value}"

    @task
    def verify(payload, expected_mapped):
        mapped = payload["mapped"]
        assert list(payload["transformed"]) == [4, 6, 8]
        assert list(payload["short_zip"]) == [(1, "a"), (2, "b")]
        assert list(payload["long_zip"]) == [(1, "a"), (2, "b"), (3, None)]
        assert list(payload["concat"]) == [1, 2, 3, "a", "b", 1, 2, 3]
        assert payload["concat"][-1] == 3
        assert list(mapped) == expected_mapped
        assert mapped == expected_mapped
        assert mapped[0] == expected_mapped[0]
        assert mapped[1:] == expected_mapped[1:]
        assert list(payload["options"]) == [[1, 3, "team"], [2, 3, "team"]]
        assert payload["name"] == "probe"
        assert payload["missing_multiple_output"] is None

        context = get_current_context()
        missing = XComArg(context["dag"].get_task("numbers"), "missing")
        with pytest.raises(XComNotFound) as caught:
            missing.resolve(context)
        assert caught.value.key == "missing"

    assert next(XComArg.iter_xcom_references(dag.param("example", 1)), None) is None

    first = numbers()
    second = letters()
    outputs = keyed()
    if os.environ.get("XCOM_ARG_PROBE_NATIVE") == "True":
        # Airflow 3.4.0 passes the total concat length to each component.
        # The native worker uses the component lengths for the mapped index.
        labels = ["first", "second"]
        expanded = expand_value.expand(
            label=labels, value=first.concat(second).map(double)
        )
        expected_mapped = [
            f"{label}:{value}" for label in labels for value in [2, 4, 6, "aa", "bb"]
        ]
    else:
        expanded = expand_value.expand(value=first)
        expected_mapped = [10, 20, 30]
    checked = verify(
        {
            "transformed": first.map(increment).map(double),
            "short_zip": first.zip(second),
            "long_zip": first.zip(second, fillvalue=None),
            "concat": first.concat(second).concat(first),
            "name": outputs["name"],
            "missing_multiple_output": outputs["missing"],
            "mapped": expanded,
            "options": options.output,
        },
        expected_mapped,
    )
    assert checked.operator.upstream_task_ids == {
        "numbers",
        "letters",
        "keyed",
        "expand_value",
        "group.options",
    }
    assert first == XComArg(first.operator)
    assert str(outputs["name"]) == (
        "{{ task_instance.xcom_pull(task_ids='keyed', "
        "dag_id='xcom_arg_probe', key='name') }}"
    )
    with pytest.raises(ValueError):
        first[0]
    with pytest.raises(TypeError):
        iter(first)
    with pytest.raises(ValueError):
        outputs["name"].map(increment)
    with pytest.raises(ValueError):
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
