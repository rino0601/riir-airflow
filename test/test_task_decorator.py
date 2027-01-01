import json
import os
import sqlite3
import subprocess
import sys
from contextlib import closing
from importlib.metadata import distribution
from pathlib import Path

import pytest


def without_upstream_decorators(root):
    # Shadow only the package ancestors. Keep all other SDK files available.
    source = distribution("apache-airflow-task-sdk").locate_file("airflow")
    target = root / "airflow"
    for excluded in ("sdk", "definitions", "decorators", None):
        target.mkdir()
        for child in source.iterdir():
            if child.name not in (
                excluded,
                "__pycache__",
                "setup_teardown.py",
                "condition.py",
            ):
                (target / child.name).symlink_to(child)
        if excluded is None:
            break
        source = source / excluded
        target = target / excluded


@pytest.mark.parametrize("mode", ["airflow", "riir"])
def test_task_decorator(tmp_path, migrated_db_factory, mode):
    probe = Path(__file__).with_name("probes") / "task_decorator.py"
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    dags = tmp_path / "dags"
    dags.mkdir()
    (dags / probe.name).write_bytes(probe.read_bytes())
    probe = dags / probe.name
    env.update(
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__DAGS_FOLDER=str(dags),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{tmp_path / 'airflow.db'}",
    )
    migrated_db_factory.prepare(tmp_path, env)
    if mode == "riir":
        without_upstream_decorators(tmp_path)
        env["PYTHONPATH"] = str(tmp_path)
    result = subprocess.run(
        [sys.executable, str(probe), mode],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        timeout=90,
    )
    assert result.returncode == 0, result.stdout
    for message in (
        "configured reason",
        "dynamic reason",
    ):
        assert message in result.stdout, result.stdout
    with closing(sqlite3.connect(tmp_path / "airflow.db")) as db:
        assert db.execute("""SELECT data->>'$.dag.default_args.__var.inlets[0].__var.name',
            data->>'$.dag.default_args.__var.outlets[0].__var.name', data->>'$.dag.tasks[0].__var.execution_timeout'
            FROM serialized_dag WHERE dag_id='asset_defaults'""").fetchone() == (
            "source",
            "report",
            300,
        )
        assert (
            db.execute("""SELECT task.value->>'$.__var.partial_kwargs.python_callable_name',
            task.value->>'$.__var.partial_kwargs.inlets[0].__var.name',
            task.value->>'$.__var.partial_kwargs.outlets[0].__var.name'
            FROM serialized_dag, json_each(data, '$.dag.tasks') task
            WHERE dag_id='decorator_probe' AND task.value->>'$.__var.task_id'='bound_sum'""").fetchone()
            == ("sum_values", "left", "total")
        )
        assert dict(
            db.execute(
                "SELECT task_id, state FROM task_instance WHERE dag_id = 'conditions' AND working_set IS TRUE"
            )
        ) == {
            "allowed": "success",
            "default_message": "skipped",
            "configured": "skipped",
            "dynamic": "skipped",
        }


def test_task_source_without_airflow(tmp_path, compat_runtime):
    python, _, env = compat_runtime
    probe = tmp_path / "source.py"
    probe.write_text(
        r"""
from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.sdk import task
from airflow.sdk.bases.decorator import DecoratedOperator, task_decorator_factory


class Example(DecoratedOperator):
    custom_operator_name = "@external"


def keep(fn):
    return fn


def external():
    return task_decorator_factory(decorated_operator_class=Example)


@task.run_if(lambda context: True)
@keep
@(
    external(
    )
)
def example():
    return "@external"


op = example().operator
assert op.get_python_source() == '@keep\ndef example():\n    return "@external"\n'
"""
    )
    subprocess.run([python, "-I", probe], env=env, check=True, timeout=30)


def test_inline_execution_hooks(tmp_path, compat_runtime):
    python, _, env = compat_runtime
    folder = tmp_path / "dags"
    folder.mkdir()
    probe = folder / "hooks.py"
    probe.write_text("""
from riir_airflow import _bootstrap
_bootstrap.activate()
from datetime import timedelta
from threading import Event
from airflow.sdk import Asset, BaseOperator, DAG
asset = Asset("report")
consumer = DAG("consumer", schedule=asset, is_paused_upon_creation=False)
events = []
def before(context):
    events.append(context["task"].task_id)

def after(context, result):
    events.append(result)

class Work(BaseOperator):
    def execute(self, context):
        events.append("execute")
        context["outlet_events"][asset].extra = {"rows":42}
        return 42

class Blocked(BaseOperator):
    def execute(self, context):
        Event().wait()

    def on_kill(self):
        events.append("killed")

with DAG("deadline", schedule=None) as deadline:
    Blocked(task_id="blocked", execution_timeout=timedelta(milliseconds=100), outlets=[asset])

with DAG("hooks", schedule=None) as dag:
    Work(task_id="work", outlets=[asset], pre_execute=before, post_execute=after)

if __name__ == "__main__":
    assert dag.test().state == "success"
    assert events == ["work", "execute", 42]
    assert deadline.test().state == "failed"
    assert events[-1] == "killed"
""")
    subprocess.run(
        [python, probe],
        env=dict(env, AIRFLOW_HOME=str(tmp_path), AIRFLOW__CORE__LOAD_EXAMPLES="False"),
        cwd=tmp_path,
        check=True,
        timeout=60,
    )

    with closing(sqlite3.connect(tmp_path / "airflow.db")) as db:
        assert db.execute("""SELECT e.source_dag_id,e.source_task_id,e.source_map_index,
            e.extra->>'$.rows',q.target_dag_id FROM asset_event e
            JOIN task_instance t ON t.id=e.source_task_instance_id AND t.run_id=e.source_run_id
            JOIN asset_dag_run_queue q ON q.asset_event_id=e.id""").fetchall() == [
            ("hooks", "work", -1, 42, "consumer")
        ]


@pytest.mark.differential
@pytest.mark.parametrize("mode", ["airflow", "compat"])
def test_python_task_forms(tmp_path, compat_runtime, migrated_db_factory, mode):
    if mode == "compat":
        python, _, env = compat_runtime
    else:
        python = sys.executable
        env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        DAG_TEST_NATIVE=str(mode == "compat"),
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    folder = tmp_path / "dags"
    folder.mkdir()
    probe = folder / "forms.py"
    probe.write_text("""
import os
if os.environ["DAG_TEST_NATIVE"] == "True":
    from riir_airflow import _bootstrap
    _bootstrap.activate()

from airflow.sdk import DAG, get_current_context, task, task_group

with DAG("forms", schedule=None) as dag:
    @task
    def start(value):
        yield from ()
        return value + 1

    @task()
    def add(value, *, amount, ti):
        assert ti is get_current_context()["ti"]
        return value + amount

    @task.python
    def split(value) -> dict:
        return {"part": value * 2}

    @task.python()
    async def finish(value):
        return value - 1

    finish(split(add(start(2), amount=4))["part"])
    add.override(task_id="mapped").partial(amount=2).expand(value=[1, 3])

    @task_group
    def batch(value):
        add(value, amount=1)

    batch.expand(value=[6, 8])

if __name__ == "__main__":
    subset = dag.partial_subset(["batch.add"])
    assert set(subset.task_ids) == {"batch.add"}
    assert subset.get_task("batch.add").get_needs_expansion()
    assert dag.test().state == "success"
""")
    subprocess.run([python, probe], env=env, cwd=tmp_path, check=True, timeout=90)
    with closing(sqlite3.connect(database)) as db:
        [(raw,)] = db.execute(
            "SELECT data FROM serialized_dag WHERE dag_id='forms'"
        ).fetchall()
        tasks = [entry["__var"] for entry in json.loads(raw)["dag"]["tasks"]]
        assert {task["task_id"]: task["python_callable_name"] for task in tasks} == {
            "start": "start",
            "add": "add",
            "split": "split",
            "finish": "finish",
            "mapped": "add",
            "batch.add": "add",
        }
        assert (
            db.execute("""SELECT t.task_id, t.state, x.key, json(x.value)
            FROM task_instance t JOIN xcom_v2 x ON x.task_instance_id=t.id
            WHERE t.dag_id='forms' ORDER BY t.task_id, t.region_index, x.key""").fetchall()
            == [
                ("add", "success", "return_value", "7"),
                ("batch.add", "success", "return_value", "7"),
                ("batch.add", "success", "return_value", "9"),
                ("finish", "success", "return_value", "13"),
                ("mapped", "success", "return_value", "3"),
                ("mapped", "success", "return_value", "5"),
                ("split", "success", "part", "14"),
                ("split", "success", "return_value", '{"part":14}'),
                ("start", "success", "return_value", "3"),
            ]
        )
