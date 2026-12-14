from test.test_native_api_activation import _child


def test_labeled_dag_dependencies():
    report = _child(
        """
import json

from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.providers.standard.operators.empty import EmptyOperator
from airflow.sdk import DAG, EdgeModifier, Label, TaskGroup, chain, chain_linear

with DAG("labeled_dependencies", schedule=None) as dag:
    start = EmptyOperator(task_id="start")
    alternate = EmptyOperator(task_id="alternate")
    finish = EmptyOperator(task_id="finish")
    with TaskGroup("build") as build:
        first = EmptyOperator(task_id="first")
        last = EmptyOperator(task_id="last")
    with TaskGroup("publish")  :
        output = EmptyOperator(task_id="output")

    start >> Label("start build") >> first
    first >> Label("same group") >> last
    last >> Label("different groups") >> output
    finish << EdgeModifier() << output.output

    modifier = Label("progressive")
    modifier.set_upstream((start, alternate))
    assert not alternate.downstream_task_ids
    modifier.set_downstream(finish)
    chain(alternate, [Label("chain")], build)

try:
    chain_linear(start, Label("invalid"), finish)
except ValueError as error:
    assert "Labels are not supported" in str(error)
else:
    raise AssertionError("chain_linear must reject labels")

print(json.dumps({
    "upstream": {task.task_id: sorted(task.upstream_task_ids) for task in dag.tasks},
    "labels": [
        dag.get_edge_info(upstream, downstream)
        for upstream, downstream in [
            (start.task_id, first.task_id),
            (first.task_id, last.task_id),
            (build.downstream_join_id, output.task_id),
            (output.task_id, finish.task_id),
            (start.task_id, finish.task_id),
            (alternate.task_id, finish.task_id),
            (alternate.task_id, first.task_id),
        ]
    ],
}))
"""
    )
    assert report["upstream"] == {
        "start": [],
        "alternate": [],
        "build.first": ["alternate", "start"],
        "build.last": ["build.first"],
        "publish.output": ["build.last"],
        "finish": ["alternate", "publish.output", "start"],
    }
    assert report["labels"] == [
        {"label": "start build"},
        {"label": "same group"},
        {"label": "different groups"},
        {"label": None},
        {"label": "progressive"},
        {"label": "progressive"},
        {"label": "chain"},
    ]


def test_labeled_nested_task_group_to_sibling():
    assert _child(
        """
import json

from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.providers.standard.operators.empty import EmptyOperator
from airflow.sdk import DAG, Label, TaskGroup

with DAG("nested_labeled_dependencies", schedule=None) as dag:
    with TaskGroup("parent"):
        with TaskGroup("nested") as nested:
            EmptyOperator(task_id="source")
        sibling = EmptyOperator(task_id="sibling")

    modifier = Label("nested output")
    modifier.set_upstream(nested)
    modifier.set_downstream(sibling)

print(json.dumps({
    "upstream": sorted(sibling.upstream_task_ids),
    "join_label": dag.get_edge_info(nested.downstream_join_id, sibling.task_id),
}))
"""
    ) == {
        "upstream": ["parent.nested.source"],
        "join_label": {"label": "nested output"},
    }
