import sys
from contextvars import copy_context
from datetime import timedelta
from functools import partial
from typing import TYPE_CHECKING, Annotated

import pytest

if sys.argv[1] != "airflow":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

import airflow.decorators as legacy
import airflow.decorators.base as legacy_base
from airflow.providers.common.compat import sdk
from airflow.providers.standard.decorators.bash import bash_task
from airflow.providers.standard.decorators.python import python_task
from airflow.providers.standard.operators.empty import EmptyOperator
from airflow.providers.standard.operators.python import PythonOperator
from airflow.sdk import (
    DAG,
    Asset,
    TaskGroup,
    TriggerRule,
    dag,
    result,
    setup,
    task,
    task_group,
    teardown,
)
from airflow.sdk.bases import decorator
from airflow.sdk.definitions import decorators, taskgroup
from airflow.sdk.definitions.decorators import TaskDecorator, TaskDecoratorCollection
from airflow.sdk.definitions.decorators.condition import run_if, skip_if
from airflow.sdk.definitions.decorators.setup_teardown import (
    ContextWrapper,
    context_wrapper,
    setup_task,
    teardown_task,
)
from airflow.sdk.definitions.decorators.task_group import task_group as group
from airflow.sdk.exceptions import AirflowException, DuplicateTaskIdFound, NodeNotFound

assert context_wrapper is ContextWrapper


@setup
def provision():
    pass


@task
def work():
    pass


@task
def release():
    pass


assert teardown(on_failure_fail_dagrun=True)(release) is release
with DAG("lifecycle", schedule=None) as lifecycle:
    start = provision()
    end = release()
    start >> end
    tasks = [start]
    wrapper = context_wrapper(tasks=tasks)
    assert isinstance(wrapper, list) and wrapper == tasks and wrapper.tasks is tasks
    with wrapper as manager:
        first = work()
        second = work()
        first >> second
    assert set(lifecycle.task_ids) == {"provision", "work", "work__1", "release"}
    assert start.operator.is_setup
    assert end.operator.is_teardown and end.operator.on_failure_fail_dagrun
    assert end.operator.trigger_rule == TriggerRule.ALL_DONE_SETUP_SUCCESS
    assert first.operator.upstream_task_ids == {"provision"}
    assert second.operator.downstream_task_ids == {"release"}
    with context_wrapper([end.operator]) as other:
        assert other is manager
        third = work()
    assert third.operator.upstream_task_ids == {"provision"}
    assert third.operator.downstream_task_ids == {"release"}
    with (
        pytest.raises(AirflowException),
        context_wrapper([first]),
    ):
        pass

    with pytest.raises(AirflowException):
        manager.add_task(first)

    with pytest.raises(RuntimeError, match="aborted"), end as single:
        assert single is manager
        interrupted = work()
        raise RuntimeError("aborted")
    assert interrupted.operator.upstream_task_ids == {"provision"}
    assert interrupted.operator.downstream_task_ids == {"release"}
    outside = work()
    assert not outside.operator.upstream_task_ids
    assert not outside.operator.downstream_task_ids

if sys.argv[1] == "riir":
    with DAG("nested_lifecycle", schedule=None):
        outer_start, outer_end = provision(), release()
        inner_start, inner_end = provision(), release()
        outer_start >> outer_end
        inner_start >> inner_end
        with outer_start as outer:
            isolated = copy_context().run(work)
            with pytest.raises(RuntimeError), context_wrapper([inner_end]) as inner:
                assert inner is outer
                inside = work()
                raise RuntimeError
            after = work()
        assert not isolated.operator.upstream_task_ids
        assert not isolated.operator.downstream_task_ids
        assert inner_start.operator.upstream_task_ids == {"provision"}
        assert inner_end.operator.downstream_task_ids == {"release"}
        assert inside.operator.upstream_task_ids == {"provision__1"}
        assert inside.operator.downstream_task_ids == {"release__1"}
        assert after.operator.upstream_task_ids == {"provision"}
        assert after.operator.downstream_task_ids == {"release"}

    with DAG("mapped_lifecycle", schedule=None):

        @setup
        def allocate(x):
            return x

        @teardown
        def free(x):
            return x

        mapped_start = allocate.expand(x=[1]).operator
        mapped_end = free.expand(x=[1]).operator
        mapped_start >> mapped_end
        with mapped_start as direct:
            assert direct is manager
            first_mapped_work = work()
        with mapped_end as direct:
            assert direct is manager
            second_mapped_work = work()
        for item in (first_mapped_work, second_mapped_work):
            assert item.operator.upstream_task_ids == {"allocate"}
            assert item.operator.downstream_task_ids == {"free"}

    with DAG("operator_lifecycle", schedule=None):
        start, end = provision(), release()
        start >> end
        with start.operator as direct:
            assert direct is manager
            middle = EmptyOperator(task_id="middle")
        assert middle.upstream_task_ids == {"provision"}
        assert middle.downstream_task_ids == {"release"}
        with pytest.raises(RuntimeError), middle:
            pass

    with DAG("one_sided_lifecycle", schedule=None):
        start, end = provision(), release()
        with end.operator as direct, start:
            assert direct is manager
            needs_release = work()
        assert needs_release.operator.upstream_task_ids == {"provision"}
        assert needs_release.operator.downstream_task_ids == {"release"}

        another_start, another_end = provision(), release()
        with another_start, another_end:
            needs_provision = work()
        assert needs_provision.operator.upstream_task_ids == {"provision__1"}
        assert needs_provision.operator.downstream_task_ids == {"release__1"}

for mark in (setup, teardown):
    with pytest.raises(AirflowException):
        mark(task_group(lambda: None))

assert legacy.dag is dag
assert legacy.setup is setup
assert legacy.task is task
assert legacy.task_group is task_group
assert legacy.teardown is teardown
assert legacy_base.TaskDecoratorCollection is TaskDecoratorCollection
assert legacy_base.TaskDecorator is TaskDecorator
assert legacy_base.DecoratedMappedOperator is decorator.DecoratedMappedOperator
assert legacy_base.DecoratedOperator is decorator.DecoratedOperator
assert legacy_base.get_unique_task_id is decorator.get_unique_task_id
assert legacy_base.task_decorator_factory is decorator.task_decorator_factory

assert decorators.dag is dag
assert decorators.task_group is task_group is group
assert decorators.setup is setup is setup_task
assert decorators.teardown is teardown is teardown_task
assert decorators.task is task and isinstance(task, TaskDecoratorCollection)
assert decorators.result is result
assert task.run_if is TaskDecoratorCollection.run_if is run_if
assert task.skip_if is TaskDecoratorCollection.skip_if is skip_if

assert task.python is python_task
assert TaskDecoratorCollection().bash is bash_task
with pytest.raises(AttributeError):
    _ = task.__missing__
with pytest.raises(AttributeError):
    _ = task.missing
with pytest.raises(TypeError):
    result(lambda: None)


@task(task_id="output")
def emit():
    return 1


assert result(t=emit) is emit
with DAG("result_probe", schedule=None):
    output = emit().operator
    assert output.task_id == "output"
    assert output.returns_dag_result


def check_loop_boundaries():
    with DAG("loop_check", schedule=None, auto_register=False) as loop_dag:

        @task
        def consume(*, loop):
            return loop

        @task_group
        def body():
            consume()

        body.loop(max_iterations=2)
        loop_dag.validate()
        member = loop_dag.get_task("body.consume").output
        with pytest.raises(ValueError):
            loop_dag.add_result(member)

        @task
        def outside(x):
            return x

        outside.expand(x=member)
        with pytest.raises(ValueError):
            loop_dag.validate()


check_loop_boundaries()

assert decorator.TaskDecorator is TaskDecorator is sdk.TaskDecorator
assert decorator.DecoratedOperator is sdk.DecoratedOperator
assert decorator.DecoratedMappedOperator is sdk.DecoratedMappedOperator
assert decorator.task_decorator_factory is sdk.task_decorator_factory
assert decorator.KeywordParameters is sdk.KeywordParameters
assert decorator.determine_kwargs is sdk.determine_kwargs


async def async_fn(x, *, y):
    return x + y


assert decorator.is_async_callable(partial(async_fn, 1))
assert decorator.determine_kwargs(async_fn, (1,), {"y": 2, "other": 3}) == {"y": 2}
with pytest.raises(ValueError):
    decorator.KeywordParameters.determine(async_fn, (1,), {"x": 2})

if TYPE_CHECKING:
    from collections.abc import Mapping

Output = Annotated[dict[str, int], "metadata"]


@task
def forward_output() -> "Output":
    return {}


@task
def unresolved_output() -> "Mapping[str, int]":
    return {}


with DAG("return_hint_probe", schedule=None):
    assert forward_output().operator.multiple_outputs
    assert not unresolved_output().operator.multiple_outputs


@task
def add(x, y, *, ti) -> dict[str, int]:
    """Add two values."""
    return {"total": x + y}


def sum_values(x, y):
    return x + y


with DAG(
    "asset_defaults",
    schedule=None,
    default_args={
        "inlets": [Asset.ref(name="source")],
        "outlets": [Asset("report")],
    },
):
    EmptyOperator(task_id="publish", execution_timeout=timedelta(minutes=5))


with DAG("decorator_probe", schedule=None):
    PythonOperator.partial(
        task_id="bound_sum",
        python_callable=partial(sum_values, 1),
        inlets=[Asset.ref(name="left")],
        outlets=[Asset("total")],
    ).expand(op_args=[[2], [3]])
    op = add(1, y=2).operator
    assert isinstance(op, decorator.DecoratedOperator)
    assert isinstance(op, PythonOperator)
    assert op.multiple_outputs and op.doc_md == "Add two values."
    assert op.task_id == "add"
    assert add(2, 3).operator.task_id == "add__1"
    with pytest.raises(TypeError):
        add(1)
    with pytest.raises(ValueError):
        add.expand(ti=[1])
    with pytest.raises(ValueError):
        add.expand(x=1)
    with pytest.raises(TypeError):
        add.partial(z=3)
    bound = add.override(task_id="mapped").partial(y=4)
    mapped = bound.expand(x=[1, 2]).operator
    assert isinstance(mapped, decorator.DecoratedMappedOperator)
    assert mapped.task_id == "mapped"
    normal = mapped.unmap({"op_kwargs": {"x": 1}})
    assert normal.task_id == mapped.task_id
    assert normal.op_kwargs == {"x": 1, "y": 4}
    strict = bound.expand_kwargs([{"x": 2, "y": 3}]).operator
    with pytest.raises(TypeError):
        strict.unmap({"op_kwargs": {"x": 2, "y": 3}})

    @task_group
    def grouped(x):
        return add(x, 1)

    assert grouped(2).operator.task_id == "grouped.add"

    @task_group(group_id="batch", tooltip="explicit")
    def batch(x, y=1):
        """literal.md"""
        add(x, y)

    first = batch(2)
    assert first.group_id == "batch"
    assert first.tooltip == "explicit" and first.doc_md == "literal.md"
    assert batch(3).group_id == "batch__1"
    assert (
        batch.override(group_id="other").partial(y=2).expand(x=[1, 2]).group_id
        == "other"
    )
    assert batch.expand_kwargs([{"x": 2}]).group_id == "batch__2"
    assert grouped.expand(x=[1]).operator.task_id == "grouped__1.add"
    assert grouped.expand_kwargs([{"x": 1}]).operator.task_id == "grouped__2.add"
    with pytest.raises(TypeError):
        grouped.expand()
    with pytest.raises(TypeError):
        grouped.partial(other=1)
    with pytest.raises(ValueError):
        grouped.expand(x=1)
    with pytest.raises(TypeError):
        grouped.expand_kwargs([1])

    @task_group
    def variadic(*args):
        raise RuntimeError("body failed")

    with pytest.raises(TypeError):
        variadic.expand_kwargs([{}])
    with pytest.raises(RuntimeError, match="body failed"):
        variadic()
    assert add.override(task_id="outside")(1, 2).operator.task_id == "outside"

    @task.bash
    def echo(message):
        return f"echo {message}"

    assert isinstance(echo("ok").operator, decorator.DecoratedOperator)

    @task
    def ordered(ti, required):
        return required

    with pytest.raises(TypeError):
        ordered()
    assert ordered(required=42).operator.op_kwargs == {"required": 42}

    if sys.argv[1] == "riir":
        # Airflow 3.4 checks operator options instead of partial callable arguments.
        with pytest.raises(TypeError):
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
        with pytest.raises(ValueError):
            cleanup.override(trigger_rule=TriggerRule.ALL_SUCCESS).expand_kwargs(
                [{"x": 1}]
            )

        @task
        def rows():
            return [{"x": 1, "y": 2}]

        upstream = rows()
        always = add.override(trigger_rule=TriggerRule.ALWAYS)
        with pytest.raises(ValueError):
            always.expand_kwargs(upstream)
        with pytest.raises(ValueError):
            always.expand(x=upstream)

assert TaskGroup is taskgroup.TaskGroup is sdk.TaskGroup
with DAG("group_boundaries", schedule=None, auto_register=False) as graph:
    finish = EmptyOperator(task_id="finish")
    with TaskGroup("outer", default_args={"retries": 3}) as outer:
        with TaskGroup("nested", group_display_name="Inner") as nested:
            left = EmptyOperator(task_id="left")
            right = EmptyOperator(task_id="right")
            join = EmptyOperator(task_id="join")
            [left, right] >> join
        assert outer["nested"] is nested and nested["join"] is join
        assert nested.label == "Inner" and join.retries == 3
        with pytest.raises(NodeNotFound):
            _ = nested["missing"]
    with pytest.raises(DuplicateTaskIdFound):
        TaskGroup("outer")
    start = EmptyOperator(task_id="start")
    start >> outer >> finish
    assert outer.roots == [left, right] and outer.leaves == [join]
    assert start.downstream_task_ids == {"outer.nested.left", "outer.nested.right"}
    assert finish.upstream_task_ids == {"outer.nested.join"}
    assert graph.task_group.topological_sort() == [start, outer, finish]
    assert graph.task_group.has_task(join)
    with TaskGroup("plain", prefix_group_id=False) as plain:
        raw = EmptyOperator(task_id="raw")
    assert plain["raw"] is raw and raw.task_id == "raw"
    with TaskGroup("empty") as empty:
        pass
    raw >> empty >> finish
    assert "raw" in finish.upstream_task_ids
    with pytest.raises(DuplicateTaskIdFound):
        EmptyOperator(task_id=outer.upstream_join_id)

    with TaskGroup("cleanup") as cleanup:
        with TaskGroup("resources"):
            acquire = EmptyOperator(task_id="acquire").as_setup()
            first_work = EmptyOperator(task_id="first_work")
            more = EmptyOperator(task_id="more")
            release = EmptyOperator(task_id="release").as_teardown(setups=acquire)
            acquire >> first_work >> more
            first_work >> release
            more >> release
        release >> EmptyOperator(task_id="finalize").as_teardown()
        independent = EmptyOperator(task_id="independent")
        more >> EmptyOperator(task_id="second").as_teardown()
    before = EmptyOperator(task_id="before")
    after = EmptyOperator(task_id="after")
    before >> cleanup >> after
    assert cleanup.roots == [acquire, independent]
    assert cleanup.leaves == [more, independent, more]
    assert before.downstream_task_ids == {acquire.task_id, independent.task_id}
    assert after.upstream_task_ids == {more.task_id, independent.task_id}


# Exclude this parse-only graph from DAG.test() serialization.
del graph


@task_group
def literal_group(value):
    EmptyOperator(task_id="always", trigger_rule=TriggerRule.ALWAYS)


with DAG("literal_group_cycle_check", schedule=None) as literal_dag:
    literal_group.expand(value=[1, 2])

literal_dag.check_cycle()

assert decorators.run_if is run_if
assert decorators.skip_if is skip_if
for factory in (run_if, skip_if):
    with pytest.raises(TypeError):
        factory(lambda context: True)(lambda: None)


class Policy:
    def allowed(self, context):
        assert context["prepared"] == context["task"].task_id
        return context["dag_run"].conf["allowed"]


def prepare(context):
    context["prepared"] = context["task"].task_id


with DAG("conditions", schedule=None) as conditions:

    @task(pre_execute=prepare)
    def allowed():
        return "ran"

    assert task.run_if(condition=Policy().allowed)(allowed) is allowed
    skip_if(lambda context: False)(allowed)
    allowed()

    @task
    def forbidden():
        raise AssertionError("skipped body ran")

    run_if(lambda context: False)(forbidden.override(task_id="default_message"))()
    task.skip_if(lambda context: (True, None), "configured reason")(
        forbidden.override(task_id="configured")
    )()
    skip_if(lambda context: (True, "dynamic reason"), skip_message="unused")(
        forbidden.override(task_id="dynamic")
    )()


if __name__ == "__main__":
    subset = conditions.partial_subset(list(conditions.task_ids))
    assert set(subset.task_ids) == set(conditions.task_ids)
    assert subset.test(run_conf={"allowed": True}).state == "success"
