import sys
from copy import deepcopy
from datetime import UTC, datetime, timedelta, timezone
from types import SimpleNamespace

import pytest

if sys.argv[1] != "airflow":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

from airflow import sdk
from airflow.providers.common.compat.sdk import ResumableJobMixin
from airflow.providers.standard.operators.python import PythonOperator
from airflow.providers.standard.sensors.python import PythonSensor
from airflow.sdk import DAG, BaseAsyncOperator, BaseOperator, TaskGroup, task
from airflow.sdk.bases import operator, resumablejobmixin, sensor
from airflow.sdk.bases.operator import chain, chain_linear, cross_downstream
from airflow.sdk.definitions.mappedoperator import MappedOperator, OperatorPartial
from airflow.sdk.exceptions import (
    AirflowRescheduleException,
    AirflowSensorTimeout,
    AirflowSkipException,
)

assert operator.BaseOperator is BaseOperator
assert operator.BaseAsyncOperator is BaseAsyncOperator
assert sdk.chain is chain
assert sdk.chain_linear is chain_linear
assert sdk.cross_downstream is cross_downstream
assert issubclass(PythonOperator, BaseOperator)


class Add(BaseAsyncOperator):
    async def aexecute(self, context):
        return context["value"] + 1


@task
def identity(value):
    return value


def increment(number):
    return number + 1


undated = BaseOperator(task_id="undated", logger_name="custom", depends_on_past=True)
assert undated.log.name == "airflow.task.operators.custom"
assert undated.ignore_first_depends_on_past is False
assert undated.start_date is None and undated.end_date is None
assert undated.dag_id == f"adhoc_{undated.owner}"
assert not undated.get_flat_relative_ids()
with pytest.raises(ValueError):
    undated.on_failure_fail_dagrun = True
dates = {
    "start_date": datetime(2026, 1, 1, 12),
    "end_date": datetime(2026, 1, 2, 12, tzinfo=timezone(timedelta(hours=-5))),
}
for dated in (
    BaseOperator(task_id="dated", **dates),
    identity.override(**dates).expand(value=[1]).operator,
    PythonOperator.partial(
        task_id="mapped_dates", python_callable=increment, **dates
    ).expand(op_args=[[1]]),
):
    assert dated.start_date.isoformat() == "2026-01-01T03:00:00+00:00"
    assert dated.end_date.isoformat() == "2026-01-02T17:00:00+00:00"


if sys.argv[1] == "without-timezone":
    raise SystemExit(0)


with DAG(
    "options",
    schedule=None,
    params={"level": "dag", "unchanged": 2},
    default_args={"owner": "root", "retries": 2, "retry_delay": 30},
) as dag:
    source = identity(3)
    with TaskGroup("group", default_args={"owner": "team", "retries": 3}):
        op = PythonOperator(
            task_id="add",
            python_callable=increment,
            op_args=[source],
            default_args={"retries": 4, "params": {"level": "defaults"}},
            params={"level": "task"},
        )
        assert dag.get_task("group.add") is op
        assert op.owner == "team" and op.retries == 4
        assert op.retry_delay == timedelta(seconds=30)
        assert op.params["level"] == "defaults" and op.params["unchanged"] == 2
        assert dag.params["level"] == "dag"
        assert op.upstream_task_ids == {"identity"}
        second = identity.override(retries=5)(op.output).operator
        assert second.retries == 5 and second.owner == "team"
        assert second.upstream_task_ids == {"group.add"}
        extra = identity(8)
        op.op_args = [extra]
        assert extra.operator.task_id in op.upstream_task_ids
        run = op.prepare_for_execution()
        run.op_args = [4]
        assert run.execute(context={}) == 5
        assert op.op_args == [extra]
        mapped = PythonOperator.partial(
            task_id="mapped", python_callable=increment
        ).expand(op_args=[[1], [2]])
        assert dag.get_task("group.mapped") is mapped

    nodes = [Add(task_id=f"n{i}") for i in range(7)]
    chain(nodes[0], nodes[1:3], nodes[3:5])
    assert nodes[1].downstream_task_ids == {"n3"}
    cross_downstream(nodes[3:5], nodes[5:])
    assert nodes[3].downstream_task_ids == {"n5", "n6"}
    chain_linear(nodes[1:3], nodes[3:5])
    assert nodes[1].downstream_task_ids == {"n3", "n4"}
    with pytest.raises(ValueError):
        chain(nodes[:2], nodes[2:5])
    with pytest.raises(TypeError):
        PythonOperator(task_id="missing")
    with pytest.raises(ValueError):
        Add(task_id="invalid", pool_slots=0)

with pytest.raises(TypeError):
    Add(task_id="invalid_queue", queue=42)

detached = Add(
    task_id="detached", task_display_name="Detached", wait_for_downstream=True
)
assert detached.task_display_name == "Detached" and detached.depends_on_past
assert detached.is_async and not detached.has_dag()
clone = deepcopy(detached)
assert clone == detached and hash(clone) == hash(detached)
clone.add_inlets(["input"])
assert clone.inlets == ["input"] and detached.inlets == []
with pytest.raises(RuntimeError):
    Add(task_id="guard", allow_nested_operators=False).execute(context={})

assert nodes[0].prepare_for_execution().execute(context={"value": 4}) == 5
with pytest.raises(ValueError):
    op.dag = DAG("other", schedule=None)

with pytest.raises(sdk.exceptions.TaskDeferred) as deferred:
    op.defer(trigger=None, method_name="complete", kwargs={"value": 7}, timeout=10)
assert deferred.value.method_name == "complete"
assert deferred.value.timeout == 10
with pytest.raises(sdk.exceptions.TaskDeferralTimeout):
    op.resume_execution("__fail__", {"error": "Trigger timeout"}, {})


assert sdk.BaseSensorOperator is sensor.BaseSensorOperator
assert sdk.PokeReturnValue is sensor.PokeReturnValue
assert issubclass(PythonSensor, sdk.BaseSensorOperator)
assert issubclass(sdk.BaseSensorOperator, BaseOperator)
assert {"reschedule", "_is_sensor"} <= PythonSensor.get_serialized_fields()
payload = {"answer": 42}
results = iter(
    [sdk.PokeReturnValue(False, "pending"), sdk.PokeReturnValue(True, payload)]
)
wait = PythonSensor(
    task_id="wait", python_callable=lambda: next(results), poke_interval=0
)
assert wait.execute({}) is payload


class Attempt:
    def __init__(self, start=None):
        self.start = start

    def get_first_reschedule_date(self, context):
        return self.start


before = datetime.now(UTC)
retry = PythonSensor(
    task_id="retry",
    python_callable=lambda: False,
    mode="reschedule",
    poke_interval=timedelta(seconds=60),
    exponential_backoff=True,
    max_wait=5,
    timeout=120,
)
with pytest.raises(AirflowRescheduleException) as scheduled:
    retry.execute({"ti": Attempt()})
assert (
    before + timedelta(seconds=5)
    <= scheduled.value.reschedule_date
    <= datetime.now(UTC) + timedelta(seconds=5)
)
expired = Attempt(before - timedelta(minutes=3))
with pytest.raises(AirflowSensorTimeout):
    retry.execute({"ti": expired})
retry.soft_fail = True
with pytest.raises(AirflowSkipException):
    retry.execute({"ti": expired})


@sensor.poke_mode_only
class LocalSensor(PythonSensor):
    pass


with pytest.raises(ValueError):
    LocalSensor(task_id="local", mode="reschedule", python_callable=lambda: True)


def fail():
    raise ValueError("broken callback")


skippable = PythonSensor(task_id="skip", python_callable=fail, never_fail=True)
with pytest.raises(AirflowSkipException) as skipped:
    skippable.execute({})
assert isinstance(skipped.value.__cause__, ValueError)
with pytest.raises(AirflowSensorTimeout):
    wait.resume_execution(
        operator.TRIGGER_FAIL_REPR,
        {"error": operator.TriggerFailureReason.TRIGGER_TIMEOUT},
        {},
    )
with pytest.raises(AirflowSkipException):
    skippable.resume_execution(
        operator.TRIGGER_FAIL_REPR,
        {"error": operator.TriggerFailureReason.TRIGGER_TIMEOUT},
        {},
    )


assert sdk.ResumableJobMixin is resumablejobmixin.ResumableJobMixin is ResumableJobMixin
with pytest.raises(TypeError):
    ResumableJobMixin()


class State(dict):
    def set(self, key, value):
        self[key] = value


class RemoteJob(ResumableJobMixin, BaseOperator):
    external_id_key = "driver"

    def execute(self, context):
        return self.execute_resumable(context=context)

    def submit_job(self, context):
        context["jobs"].append({"id": len(context["jobs"])})
        return context["jobs"][-1]

    def get_job_status(self, external_id, context):
        return context["statuses"][external_id["id"]]

    def is_job_active(self, status):
        return status == "running"

    def is_job_succeeded(self, status):
        return status == "done"

    def poll_until_complete(self, external_id, context):
        if context.get("interrupt"):
            raise InterruptedError
        context["polled"].append(external_id)
        return "polled"

    def get_job_result(self, external_id, context):
        return external_id


store = State()
ctx = dict(task_state_store=store, jobs=[], polled=[], interrupt=True)
remote = RemoteJob(task_id="remote")
with pytest.raises(InterruptedError):
    remote.execute(ctx)
first = {"id": 0}
assert store == {"driver": first}
ctx.update(interrupt=False, statuses={})
with pytest.raises(KeyError) as missing_status:
    remote.execute(ctx)
assert missing_status.value.args == (0,)
assert store == {"driver": first}
assert ctx["jobs"] == [first]
assert ctx["polled"] == []
ctx.update(statuses=["running"])
assert remote.execute(ctx) == "polled"
ctx.update(statuses=["done"])
assert remote.execute(ctx) == first
assert ctx["jobs"] == ctx["polled"] == [first]
ctx.update(statuses=["failed"])
assert remote.execute(ctx) == {"id": 1}
assert store == {"driver": {"id": 1}}
with DAG("non_durable", default_args={"durable": False}, schedule=None):
    temporary = RemoteJob(task_id="temporary")
assert temporary.execute(ctx) == {"id": 2}
assert store == {"driver": {"id": 1}}
del ctx["task_state_store"]
assert remote.execute(ctx) == {"id": 3}
assert ctx["jobs"] == ctx["polled"]


def render_index(mapped_task, index):
    ti = SimpleNamespace(map_index=index, task=mapped_task)
    context = dict(dag=dag, dag_run=SimpleNamespace(conf={}), ti=ti, task=mapped_task)
    mapped_task.render_template_fields(context)
    assert context["task"] is ti.task
    assert dag.get_task(mapped_task.task_id) is mapped_task
    return ti.task


with dag:
    partial = PythonOperator.partial(task_id="validated", python_callable=increment)
    assert isinstance(partial, OperatorPartial)
    with pytest.raises(TypeError):
        partial.expand()
    with pytest.raises(TypeError):
        partial.expand(unknown=[1])
    with pytest.raises(ValueError):
        partial.expand(op_args=1)
    with pytest.raises(TypeError):
        partial.expand(python_callable=[increment])
    with pytest.raises(TypeError):
        partial.expand_kwargs([1])
    assert isinstance(partial.expand(op_args=[[5]]), MappedOperator)
    rows = PythonOperator.partial(
        task_id="rows", python_callable=increment, op_args=[0], params={"keep": 1}
    ).expand_kwargs([{"op_args": [4], "params": {"extra": 2}}], strict=False)
    strict = PythonOperator.partial(
        task_id="strict", python_callable=increment, op_args=[0]
    ).expand_kwargs([{"op_args": [4]}])
    decorated = identity.expand(value=["first", "second"]).operator
    dependent = PythonOperator.partial(
        task_id="dependent", python_callable=increment
    ).expand(op_args=decorated.output)
    with pytest.raises(ValueError):
        PythonOperator.partial(task_id="invalid_key", python_callable=increment).expand(
            op_args=[source["custom"]]
        )

assert list(dependent.iter_mapped_dependencies()) == [decorated]
assert list(decorated.iter_mapped_dependants()) == [dependent]
assert dependent.is_mapped and dependent.get_needs_expansion()
assert dependent.upstream_task_ids == {decorated.task_id}
assert render_index(mapped, 1).execute(context={}) == 3
assert render_index(mapped, 0).execute(context={}) == 2
assert render_index(mapped, 1).op_args == [2]
assert render_index(mapped, 0).op_args == [1]
assert render_index(decorated, 1).op_kwargs == {"value": "second"}
assert render_index(decorated, 1).execute(context={"dag": dag}) == "second"
row = render_index(rows, 0)
assert row.op_args == [4]
assert row.execute(context={}) == 5
assert row.params["keep"] == 1 and row.params["extra"] == 2
with pytest.raises(TypeError):
    render_index(strict, 0)


class Envelope:
    template_fields = ("payload", "parent")

    def __init__(self):
        self.payload = ["{{ n }}", {"key": "{{ n + 1 }}"}]
        self.parent = self


with DAG("native_render", schedule=None, render_template_as_native_obj=True):
    envelope = Envelope()
    templated_task = PythonOperator(
        task_id="nested",
        python_callable=increment,
        op_args=[envelope],
        op_kwargs=lambda context, jinja_env: {"n": context["n"]},
    )
    templated_task.render_template_fields({"n": 41})
    assert envelope.payload == [41, {"key": 42}]
    assert envelope.parent is envelope
    assert templated_task.op_kwargs == {"n": 41}


class CustomOperator(BaseOperator):
    template_fields = ("config",)

    def _render_nested_template_fields(self, value, context, jinja_env, seen_oids):
        if isinstance(value, SimpleNamespace) and id(value) not in seen_oids:
            seen_oids.add(id(value))
            value.name = self.render_template(value.name, context, jinja_env, seen_oids)
        else:
            super()._render_nested_template_fields(value, context, jinja_env, seen_oids)

    def execute(self, context):
        return self.config.name


custom = CustomOperator(task_id="custom_template")
custom.config = SimpleNamespace(name="{{ name }}")
custom.render_template_fields({"name": "rendered"})
assert custom.config.name == "rendered"
