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
with pytest.raises(AirflowDagCycleException):
    graph.check_cycle()
