import os

import pytest

if os.environ["DAG_TEST_NATIVE"] == "True":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

from airflow.dag_processing.dagbag import DagBag
from airflow.sdk import Asset, asset, task


@asset(
    schedule=None,
    dag_id="produce",
    dag_display_name="Production",
    name="report",
    uri="x-report://daily",
    extra={"format": "csv"},
    tags=["reports"],
)
def generate(self, context, outlet_events, *, count=3):
    assert self.name == "report" and self.uri == "x-report://daily"
    assert context["outlet_events"] is outlet_events
    assert context["dag_run"].conf["label"] == "run" and count == 3


@asset.multi(schedule=None, outlets=[Asset("summary"), Asset("archive")])
def publish(report, context, outlet_events, optional=None):
    assert report.name == "report" and optional is None


@asset(schedule=None)
@task
def stacked():
    return "task result"


if __name__ == "__main__":
    bag = DagBag(collect_dags=False)
    dags = {d.dag_id: d for d in bag.process_file(__file__)}
    assert not bag.import_errors, bag.import_errors
    assert set(dags) == {"produce", "publish", "stacked"}
    dag = dags["produce"]
    assert dag.dag_display_name == "Production"
    assert dag.tags == {"reports"} and not dag.catchup
    op = dag.get_task("generate")
    assert not op.inlets
    (report,) = op.outlets
    assert (report.name, report.uri, report.extra) == (
        "report",
        "x-report://daily",
        {"format": "csv"},
    )
    assert dag.test(run_conf={"label": "run"}).state == "success"
    publish = dags["publish"].get_task("publish")
    assert publish.inlets == [Asset.ref(name="report")]
    assert [a.name for a in publish.outlets] == ["summary", "archive"]
    assert dags["publish"].test().state == "success"
    stacked = dags["stacked"].get_task("stacked")
    assert [a.name for a in stacked.outlets] == ["stacked"]
    assert dags["stacked"].test().state == "success"

    def plain():
        pass

    def positional(value, /):
        pass

    def args(*values):
        pass

    def kwargs(**values):
        pass

    with pytest.raises(TypeError):
        asset(plain)
    with pytest.raises(TypeError, match="schedule"):
        asset()
    with pytest.raises(ValueError, match="no outlets"):
        asset.multi(schedule=None, outlets=[])(plain)
    for func in (positional, args, kwargs):
        with pytest.raises(TypeError, match="not supported in @asset"):
            asset(schedule=None)(func)
    with pytest.raises(TypeError, match="outlets"):
        asset(schedule=None)(task(outlets=[Asset("other")])(plain))
