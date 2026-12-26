import sys
from copy import deepcopy

import pytest

if sys.argv[1] == "riir":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

import airflow
from airflow.decorators import dag as legacy_dag
from airflow.models.dag import DAG as LegacyDAG
from airflow.providers.standard.operators.empty import EmptyOperator
from airflow.sdk import DAG, TaskGroup, dag
from airflow.sdk.definitions.dag import DAG as DefinedDAG
from airflow.sdk.definitions.dag import dag as defined_dag
from airflow.sdk.exceptions import (
    AirflowDagCycleException,
    DuplicateTaskIdFound,
    TaskGroupCycleDeprecationWarning,
    TaskNotFound,
)

assert airflow.DAG is DefinedDAG is LegacyDAG is DAG
assert dag is defined_dag is legacy_dag
with pytest.raises(ValueError, match="start_date"):
    DAG("invalid", schedule="@daily", catchup=True)
with pytest.raises(ValueError, match="tag"):
    DAG("invalid", tags=["x" * 101])
with pytest.raises(ValueError, match="MANUAL"):
    DAG("invalid", allowed_run_types=["scheduled"])


@dag(schedule=None, tags=["example"], default_args={"owner": "team"})
def assembled(region="east"):
    """A small graph."""
    head = EmptyOperator(task_id="start")
    with TaskGroup("group") as group:
        EmptyOperator(task_id="nested")
    head >> group


graph = assembled()
graph.validate()
assert graph.doc_md == "A small graph."
assert graph.params["region"] == "east"
assert graph.owner == "team"
assert graph["group"] is graph.task_group_dict["group"]
assert graph.get_task("start") is graph["start"]
assert graph.roots == [graph["start"]]
assert graph.leaves == [graph["group.nested"]]
assert list(graph.topological_sort()) == [graph["start"], graph["group.nested"]]
assert deepcopy(graph) == graph
subset = graph.partial_subset(["start"])
assert subset.task_ids == ["start"]
assert not subset["start"].downstream_task_ids
assert graph["start"].downstream_task_ids == {"group.nested"}
with pytest.raises(TaskNotFound):
    graph.get_task("missing")
with graph, pytest.raises(DuplicateTaskIdFound):
    EmptyOperator(task_id="start")
graph.check_cycle()
graph.set_dependency("group.nested", "start")
with pytest.raises(
    AirflowDagCycleException,
    match=r"Cycle detected in Dag: assembled\. Faulty task: group\.nested",
):
    graph.check_cycle()


class ReverseGroup(TaskGroup):
    def topological_sort(self, *, group_dict=None):
        return super().topological_sort(group_dict=group_dict)[::-1]


with DAG("passes", schedule=None) as passes:
    end = EmptyOperator(task_id="end")
    with ReverseGroup("middle") as middle:
        first = EmptyOperator(task_id="first")
        second = EmptyOperator(task_id="second")
    start = EmptyOperator(task_id="start")
    free = EmptyOperator(task_id="free")
    start >> middle >> end

order = passes.task_group.topological_sort(group_dict=passes.task_group_dict)
assert all(a is b for a, b in zip(order, [start, free, middle, end], strict=True))
assert all(
    a is b
    for a, b in zip(
        passes.topological_sort(), [start, free, second, first, end], strict=True
    )
)

with DAG("siblings", schedule=None) as siblings:
    tail = EmptyOperator(task_id="tail")
    with TaskGroup("left") as left:
        with TaskGroup("nested"):
            source = EmptyOperator(task_id="source")
            sink = EmptyOperator(task_id="sink")
    independent = EmptyOperator(task_id="independent")
    with TaskGroup("right") as right:
        bridge = EmptyOperator(task_id="bridge")
    source >> bridge >> sink >> tail

with pytest.warns(
    TaskGroupCycleDeprecationWarning,
    match="left and right depend on each other in a cycle",
):
    siblings.check_cycle()
assert all(
    a is b
    for a, b in zip(
        siblings.task_group.topological_sort(),
        [left, right, independent, tail],
        strict=True,
    )
)

# An internal parent makes sink a non-root. Its external dependency still
# participates in cycle diagnostics, but no longer constrains display order.
source >> sink
with pytest.warns(TaskGroupCycleDeprecationWarning, match="left and right"):
    siblings.check_cycle()
assert all(
    a is b
    for a, b in zip(
        siblings.task_group.topological_sort(),
        [left, independent, right, tail],
        strict=True,
    )
)
