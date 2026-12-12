import sys
from functools import partial

import pytest

if sys.argv[1] == "provider-first":
    from airflow.providers.common.compat.sdk import DecoratedOperator as Preloaded

if sys.argv[1] != "airflow":
    import riir_airflow.scheduler  # noqa: F401

from airflow.providers.common.compat import sdk
from airflow.providers.standard.operators.python import PythonOperator
from airflow.sdk import DAG, TriggerRule, dag, result, setup, task, task_group, teardown
from airflow.sdk.bases import decorator
from airflow.sdk.definitions import decorators
from airflow.sdk.definitions.decorators import TaskDecorator, TaskDecoratorCollection
from airflow.sdk.definitions.decorators.condition import run_if, skip_if
from airflow.sdk.definitions.decorators.setup_teardown import setup_task, teardown_task
from airflow.sdk.definitions.decorators.task_group import task_group as group
from airflow.sdk.providers_manager_runtime import ProvidersManagerTaskRuntime

assert decorators.dag is dag
assert decorators.task_group is task_group is group
assert decorators.setup is setup is setup_task
assert decorators.teardown is teardown is teardown_task
assert decorators.task is task and isinstance(task, TaskDecoratorCollection)
assert decorators.result is result
assert task.run_if is TaskDecoratorCollection.run_if is run_if
assert task.skip_if is TaskDecoratorCollection.skip_if is skip_if
registered = ProvidersManagerTaskRuntime().taskflow_decorators
assert task.python is registered["python"]
assert TaskDecoratorCollection().bash is registered["bash"]
with pytest.raises(
    AttributeError, match="TaskDecoratorCollection has no attribute '__missing__'"
):
    _ = task.__missing__
with pytest.raises(AttributeError, match="task decorator 'missing' not found"):
    _ = task.missing
with pytest.raises(TypeError, match="@result must be used on top"):
    result(lambda: None)


@task(task_id="output")
def emit():
    return 1


assert result(t=emit) is emit
with DAG("result_probe", schedule=None):
    output = emit().operator
    assert output.task_id == "output"
    assert output.returns_dag_result

assert decorator.TaskDecorator is TaskDecorator is sdk.TaskDecorator
assert decorator.DecoratedOperator is sdk.DecoratedOperator
assert decorator.DecoratedMappedOperator is sdk.DecoratedMappedOperator
assert decorator.task_decorator_factory is sdk.task_decorator_factory
assert decorator.KeywordParameters is sdk.KeywordParameters
assert decorator.determine_kwargs is sdk.determine_kwargs
if sys.argv[1] == "provider-first":
    assert Preloaded is decorator.DecoratedOperator


async def async_fn(x, *, y):
    return x + y


assert decorator.is_async_callable(partial(async_fn, 1))
assert decorator.determine_kwargs(async_fn, (1,), {"y": 2, "other": 3}) == {"y": 2}
with pytest.raises(ValueError, match="reserved"):
    decorator.KeywordParameters.determine(async_fn, (1,), {"x": 2})


@task
def add(x, y, *, ti) -> dict[str, int]:
    """Add two values."""
    return {"total": x + y}


with DAG("decorator_probe", schedule=None):
    op = add(1, y=2).operator
    assert isinstance(op, decorator.DecoratedOperator)
    assert isinstance(op, PythonOperator)
    assert op.multiple_outputs and op.doc_md == "Add two values."
    assert op.task_id == "add"
    assert add(2, 3).operator.task_id == "add__1"
    with pytest.raises(TypeError, match="missing"):
        add(1)
    with pytest.raises(ValueError, match="context variable"):
        add.expand(ti=[1])
    with pytest.raises(ValueError, match="unexpected type"):
        add.expand(x=1)
    with pytest.raises(TypeError, match="unexpected keyword"):
        add.partial(z=3)
    bound = add.override(task_id="mapped").partial(y=4)
    mapped = bound.expand(x=[1, 2]).operator
    assert isinstance(mapped, decorator.DecoratedMappedOperator)
    assert mapped.task_id == "mapped"
    normal = mapped.unmap({"op_kwargs": {"x": 1}})
    assert normal.task_id == mapped.task_id
    assert normal.op_kwargs == {"x": 1, "y": 4}
    strict = bound.expand_kwargs([{"x": 2, "y": 3}]).operator
    with pytest.raises(TypeError, match="mapping already partial"):
        strict.unmap({"op_kwargs": {"x": 2, "y": 3}})

    @task_group
    def grouped(x):
        return add(x, 1)

    assert grouped(2).operator.task_id == "grouped.add"

    @task.bash
    def echo(message):
        return f"echo {message}"

    assert isinstance(echo("ok").operator, decorator.DecoratedOperator)

    @task
    def ordered(ti, required):
        return required

    with pytest.raises(TypeError, match="required"):
        ordered()
    assert ordered(required=42).operator.op_kwargs == {"required": 42}

    if sys.argv[1] == "riir":
        # Airflow 3.4 checks operator options instead of partial callable arguments.
        with pytest.raises(TypeError, match="mapping already partial"):
            bound.expand(y=[1, 2])

        @task
        def label(task_id):
            return task_id

        assert label.expand(task_id=["first"]).operator.task_id == "label"

        @teardown
        def cleanup(x):
            return x

        cleanup_op = cleanup.expand_kwargs([{"x": 1}]).operator
        assert cleanup_op.is_teardown
        assert cleanup_op.trigger_rule == TriggerRule.ALL_DONE_SETUP_SUCCESS
        with pytest.raises(ValueError, match="Trigger rule not configurable"):
            cleanup.override(trigger_rule=TriggerRule.ALL_SUCCESS).expand_kwargs(
                [{"x": 1}]
            )

        @task
        def rows():
            return [{"x": 1, "y": 2}]

        upstream = rows()
        always = add.override(trigger_rule=TriggerRule.ALWAYS)
        with pytest.raises(ValueError, match="always"):
            always.expand_kwargs(upstream)
        with pytest.raises(ValueError, match="always"):
            always.expand(x=upstream)
