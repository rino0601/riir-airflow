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


with DAG("setup_dependencies", schedule=None) as dependencies:
    setup = EmptyOperator(task_id="setup").as_setup()
    work = EmptyOperator(task_id="work")
    finish = EmptyOperator(task_id="finish", trigger_rule="all_done")
    setup >> work >> finish
    EmptyOperator(task_id="cleanup").as_teardown(setups=setup)

dependencies.validate_setup_teardown()
dependencies.validate()
setup >> finish
for validate in (dependencies.validate_setup_teardown, dependencies.validate):
    with pytest.raises(ValueError) as error:
        validate()
    assert str(error.value) == (
        "Setup tasks must be followed with trigger rule ALL_SUCCESS."
    )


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

# Acyclic task chains return to their starting group in the sibling graph.
with DAG("many_cycles", schedule=None) as many_cycles:
    for i in range(12):
        with TaskGroup(f"g{i}"):
            source = EmptyOperator(task_id="source")
            sink = EmptyOperator(task_id="sink")
        previous = source
        for j in range({0: 6, 1: 4}.get(i, 1)):
            step = EmptyOperator(task_id=f"step{i}_{j}")
            previous >> step
            previous = step
        previous >> sink

with pytest.warns(TaskGroupCycleDeprecationWarning) as caught:
    many_cycles.check_cycle()
assert [str(w.message) for w in caught] == [
    "Dag 'many_cycles': g0, step0_0, step0_1, step0_2, step0_3 and 2 more; "
    "g1, step1_0, step1_1, step1_2 and step1_3; "
    "g2 and step2_0; g3 and step3_0; g4 and step4_0; g5 and step5_0; "
    "g6 and step6_0; g7 and step7_0; g8 and step8_0; g9 and step9_0 "
    "depend on each other in a cycle (2 more cycles not listed). Cyclic TaskGroup "
    "dependencies are deprecated and will fail Dag parsing in Airflow 3.5. See "
    '"Cyclic TaskGroup dependencies" in the docs.'
]


with DAG("subset_groups", schedule=None) as grouped:
    first = EmptyOperator(task_id="first")
    middle = EmptyOperator(task_id="middle")
    with TaskGroup("outer"):
        with TaskGroup("inner"):
            target = EmptyOperator(task_id="target")
        with TaskGroup("other"):
            EmptyOperator(task_id="unused")
    first >> middle >> target

part = grouped.partial_subset(
    "target", include_upstream=False, include_direct_upstream=True
)
assert set(part.task_ids) == {"middle", "outer.inner.target"}
assert set(part.task_group_dict) == {"outer", "outer.inner"}
assert part["outer.inner"].children[target.task_id] is part[target.task_id]
assert part[target.task_id].dag is part
assert not part["middle"].upstream_task_ids
assert grouped["middle"].upstream_task_ids == {"first"}
assert set(
    grouped.partial_subset(["first"], include_downstream=True, depth=1).task_ids
) == {"first", "middle"}
assert set(dependencies.partial_subset(["setup"], include_upstream=False).task_ids) == {
    "setup",
    "cleanup",
}

with DAG("group_relatives", schedule=None) as workflow:
    prepare = EmptyOperator(task_id="prepare").as_setup()
    before = EmptyOperator(task_id="before")
    with TaskGroup("stage") as stage:
        item = EmptyOperator(task_id="item")
    after = EmptyOperator(task_id="after")
    cleanup = EmptyOperator(task_id="cleanup").as_teardown(setups=prepare)
    prepare >> before >> stage >> after >> cleanup

assert stage.get_dag() is workflow and stage.dag_id == workflow.dag_id
assert stage.upstream_list == [before] and stage.downstream_list == [after]
assert stage.get_direct_relative_ids(upstream=True) == {"before"}
assert stage.get_flat_relative_ids(depth=0) == set()
assert stage.get_flat_relative_ids(depth=1) == {"after"}
assert stage.get_flat_relative_ids() == {"after", "cleanup"}
assert {t.task_id for t in stage.get_flat_relatives(upstream=True)} == {
    "prepare",
    "before",
}
assert list(stage.get_upstreams_only_setups()) == [prepare]
assert list(stage.get_upstreams_only_setups_and_teardowns()) == [prepare, cleanup]
assert {t.task_id for t in stage.get_upstreams_follow_setups()} == {
    "before",
    "prepare",
    "cleanup",
}
with pytest.raises(ValueError, match="depth"):
    stage.get_flat_relative_ids(depth=-1)
