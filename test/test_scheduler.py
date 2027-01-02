import json
import os
import pickle
import shutil
import socket
import sqlite3
import subprocess
import sys
import time
import zlib
from contextlib import closing
from datetime import datetime, timedelta
from pathlib import Path
from uuid import UUID

import pytest

from .probes.support import execution_api, process


@pytest.mark.parametrize(
    "scenario",
    ["startup", "success", "retry", "conflict", "recover", "exhaust", "single"],
)
def test_scheduler(tmp_path, migrated_db_factory, scenario, isolated_airflow):
    dags = tmp_path / "dags"
    dags.mkdir()
    shutil.copy(Path(__file__).parent / "probes/dags/schedule_probe.py", dags)
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env.update(
        AIRFLOW__WORKERS__EXECUTION_API_RETRIES="1" if scenario == "single" else "2",
        AIRFLOW__WORKERS__EXECUTION_API_RETRY_WAIT_MIN="1",
        AIRFLOW__WORKERS__EXECUTION_API_RETRY_WAIT_MAX="1",
        RIIR_PROCTITLE_LIVE="live-value",
        PROBE_RETRY="1" if scenario == "retry" else "0",
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__DAGS_FOLDER=str(dags),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__CORE__DAGS_ARE_PAUSED_AT_CREATION="False",
        AIRFLOW__API_AUTH__JWT_SECRET="schedule-probe-test-secret-" * 3,
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{tmp_path / 'airflow.db'}",
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    if scenario == "startup":
        isolated_airflow("sdk/execution_time/coordinator.py")
        log = tmp_path / "scheduler.log"
        with (
            closing(sqlite3.connect(database)) as db,
            process(
                ["-m", "riir_airflow", "scheduler"], log, env=env, cwd=tmp_path
            ) as scheduler,
        ):
            deadline = time.monotonic() + 60
            while not db.execute(
                "SELECT 1 FROM job WHERE job_type='SchedulerJob' AND state='running'"
            ).fetchone():
                assert scheduler.poll() is None and time.monotonic() < deadline, (
                    log.read_text()
                )
            scheduler.terminate()
            assert scheduler.wait(timeout=15) == 0, log.read_text()
        return
    deny_writes = scenario in ("recover", "exhaust", "single")
    if deny_writes:
        mode = database.stat().st_mode
        database.chmod(0o400)
        try:
            if os.access(database, os.W_OK, effective_ids=True):
                pytest.skip("Process can write to a read-only metadata database")
        finally:
            database.chmod(mode)
    subprocess.run(
        [sys.executable, "-m", "airflow", "dag-processor", "--num-runs", "1"],
        env=env,
        cwd=tmp_path,
        check=True,
        timeout=90,
    )
    if scenario == "success":
        isolated_airflow("utils/log/task_log_address.py")
        env["AIRFLOW__LOGGING__LOG_FILENAME_TEMPLATE"] = (
            "{{ ti.dag_id }}/{{ ti.task_id }}-{{ ti.map_index }}-{{ try_number }}.log"
        )
    elif scenario == "retry":
        env["AIRFLOW__LOGGING__LOG_FILENAME_TEMPLATE"] = (
            "{dag_id}/{task_id}-{try_number}.log"
        )
    log = tmp_path / "scheduler.log"
    with (
        closing(sqlite3.connect(database)) as db,
        execution_api(tmp_path, env),
        socket.socket() as listener,
    ):
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(60)
        env["PROBE_PORT"] = str(listener.getsockname()[1])
        assert db.execute("SELECT state FROM dag_run").fetchall() == []
        with process(
            ["-m", "riir_airflow", "scheduler"], log, env=env, cwd=tmp_path
        ) as scheduler:
            try:
                conn, _ = listener.accept()
                with conn:
                    conn.settimeout(10)
                    assert conn.recv(1) == b"1"
                    assert db.execute(
                        "SELECT state,run_type FROM dag_run"
                    ).fetchall() == [("running", "scheduled")]
                    assert dict(
                        db.execute("SELECT task_id,state FROM task_instance")
                    ) == {"work": "running", "finish": None}
                    if scenario == "success":
                        if sys.platform.startswith("linux"):
                            (ti_id,) = db.execute(
                                "SELECT id FROM task_instance WHERE task_id='work'"
                            ).fetchone()
                            assert (tmp_path / "supervisor").read_text() == (
                                f"airflow supervisor: {UUID(ti_id)}"
                            )
                        config, task_trace, run_trace = db.execute(
                            "SELECT t.executor_config,t.context_carrier,d.context_carrier "
                            "FROM task_instance t JOIN dag_run d USING(dag_id,run_id) "
                            "WHERE t.task_id='finish'"
                        ).fetchone()
                        assert pickle.loads(config) == {}
                        for trace in (task_trace, run_trace):
                            carrier = json.loads(trace)
                            assert carrier["__type"] == "dict"
                            assert carrier["__var"]["traceparent"].startswith("00-")
                    if scenario == "conflict":
                        # An external state change wins over a late success report.
                        db.execute(
                            "UPDATE task_instance SET state='failed' WHERE task_id='work'"
                        )
                        db.commit()
                    if deny_writes:
                        # Deny new writers without blocking the live scheduler's
                        # heartbeat on its already-open connection.
                        database.chmod(0o400)
                        try:
                            conn.sendall(b"2")
                            deadline = time.monotonic() + 60
                            event = (
                                "HTTP 503"
                                if scenario == "recover"
                                else "Workload finished"
                            )
                            while event not in log.read_text():
                                assert (
                                    scheduler.poll() is None
                                    and time.monotonic() < deadline
                                )
                            assert db.execute(
                                "SELECT state FROM task_instance WHERE task_id='work'"
                            ).fetchone() == ("running",)
                        finally:
                            database.chmod(mode)
                    else:
                        conn.sendall(b"2")
                if scenario in ("exhaust", "single"):
                    assert "API_SERVER_ERROR" in log.read_text()
                    assert ("HTTP 503" in log.read_text()) == (scenario == "exhaust")
                    scheduler.terminate()
                    assert scheduler.wait(timeout=30) == 0
                    assert db.execute(
                        "SELECT state FROM task_instance WHERE task_id='work'"
                    ).fetchone() != ("success",)
                    assert not (tmp_path / "finished").exists()
                    return
                deadline = time.monotonic() + 60
                if scenario == "retry":
                    while not (
                        row := db.execute(
                            "SELECT end_date,retry_reason,retry_delay_override FROM task_instance "
                            "WHERE task_id='work' AND state='failed' AND archived_reason='retry'"
                        ).fetchone()
                    ):
                        assert scheduler.poll() is None and time.monotonic() < deadline
                    end, reason, delay = row
                    assert (reason, delay) == ("retry 요청", 120.25)
                    (retry_at,) = db.execute(
                        "SELECT retry_at FROM task_instance WHERE task_id='work' AND state='up_for_retry'"
                    ).fetchone()
                    assert datetime.fromisoformat(retry_at) == datetime.fromisoformat(
                        end
                    ) + timedelta(seconds=delay)
                    assert (tmp_path / "attempts").read_text().splitlines() == ["1"]
                    # Make the retry due without waiting for the policy delay.
                    db.execute(
                        "UPDATE task_instance SET retry_at=CURRENT_TIMESTAMP "
                        "WHERE task_id='work' AND state='up_for_retry'"
                    )
                    db.commit()
                while db.execute("SELECT state FROM dag_run").fetchone() == (
                    "running",
                ):
                    assert scheduler.poll() is None and time.monotonic() < deadline
                if scenario == "conflict":
                    assert db.execute("SELECT state FROM dag_run").fetchall() == [
                        ("failed",)
                    ]
                    assert db.execute(
                        "SELECT state FROM task_instance WHERE task_id='work'"
                    ).fetchone() == ("failed",)
                    assert not (tmp_path / "finished").exists()
                    scheduler.terminate()
                    assert scheduler.wait(timeout=30) == 0
                    assert "server_terminated" in log.read_text()
                    return
                assert db.execute("SELECT state FROM dag_run").fetchall() == [
                    ("success",)
                ]
                assert db.execute(
                    "SELECT count(*) FROM task_instance WHERE state='success' AND scheduled_dttm IS NOT NULL AND queued_dttm IS NOT NULL"
                ).fetchone() == (2,)
                if scenario == "retry":
                    assert (tmp_path / "attempts").read_text().splitlines() == [
                        "1",
                        "2",
                    ]
                    assert db.execute(
                        "SELECT try_number,state FROM task_instance "
                        "WHERE task_id='work' AND working_set IS TRUE"
                    ).fetchall() == [(2, "success")]
                logs = tmp_path / "logs" / "schedule_probe"
                if scenario == "success":
                    assert (logs / "work--1-1.log").is_file()
                elif scenario == "retry":
                    assert (logs / "work-1.log").is_file()
                    assert (logs / "work-2.log").is_file()
                assert (tmp_path / "finished").read_text() == "done"
                scheduler.terminate()
                assert scheduler.wait(timeout=15) == 0
                assert db.execute(
                    "SELECT state FROM job WHERE job_type='SchedulerJob' AND end_date IS NOT NULL"
                ).fetchall() == [("success",)]
            except Exception as error:
                error.add_note(log.read_text())
                raise


def test_manual_snapshot_dependencies(tmp_path, compat_runtime, migrated_db_factory):
    python, _, env = compat_runtime
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__COMPRESS_SERIALIZED_DAGS="True",
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__CORE__DAGS_ARE_PAUSED_AT_CREATION="False",
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    dags = tmp_path / "dags"
    dags.mkdir()
    probe = tmp_path / "manual.py"
    probe.write_text("""
from riir_airflow import _bootstrap
_bootstrap.activate()
from airflow.sdk import DAG, TaskGroup, task

with DAG("manual", schedule=None) as dag:
    @task
    def first():
        return 1

    @task
    def last():
        return 2

    start = first()
    with TaskGroup("outer") as outer:
        with TaskGroup("inner") as inner:
            last.override(task_id="left")()
            last.override(task_id="right")()
        inner >> last.override(task_id="join")()
    with TaskGroup("finish", prefix_group_id=False) as finish:
        last()
    start >> outer >> finish

if __name__ == "__main__":
    assert dag.test().state == "success"
""")
    source = dags / probe.name
    shutil.copy(probe, source)
    subprocess.run([python, probe], env=env, cwd=tmp_path, check=True, timeout=60)
    source.unlink()
    probe.unlink()
    stock = tmp_path / "stock"
    stock.mkdir()
    with (
        closing(sqlite3.connect(database)) as db,
        closing(sqlite3.connect(stock / "airflow.db")) as baseline,
    ):
        db.execute("UPDATE dag_run SET state='running', end_date=NULL")
        db.execute(
            "UPDATE task_instance SET state=CASE WHEN task_id='first' THEN 'failed' END, working_set=1"
        )
        db.commit()
        db.backup(baseline)
        query = """SELECT t.task_id,t.state,r.state FROM task_instance t
                   JOIN dag_run r USING(dag_id,run_id) ORDER BY t.task_id"""
        subprocess.run(
            [sys.executable, "-m", "airflow", "scheduler", "--num-runs", "5"],
            env=dict(
                env,
                AIRFLOW_HOME=str(stock),
                AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{stock / 'airflow.db'}",
                AIRFLOW__CORE__EXECUTOR="LocalExecutor",
                AIRFLOW__CORE__PARALLELISM="1",
            ),
            cwd=stock,
            check=True,
            timeout=90,
        )
        expected = baseline.execute(query).fetchall()
        assert expected == [
            ("first", "failed", "failed"),
            ("last", "upstream_failed", "failed"),
            ("outer.inner.left", "upstream_failed", "failed"),
            ("outer.inner.right", "upstream_failed", "failed"),
            ("outer.join", "upstream_failed", "failed"),
        ]
        log = tmp_path / "scheduler.log"
        with (
            log.open("w") as output,
            subprocess.Popen(
                [python, "-m", "riir_airflow", "scheduler"],
                env=env,
                cwd=tmp_path,
                stdout=output,
                stderr=subprocess.STDOUT,
            ) as scheduler,
        ):
            try:
                deadline = time.monotonic() + 60
                while db.execute(query).fetchall() != expected:
                    assert scheduler.poll() is None and time.monotonic() < deadline, (
                        log.read_text()
                    )
            finally:
                scheduler.terminate()
                assert scheduler.wait(timeout=15) == 0, log.read_text()


@pytest.mark.parametrize("directory", [".", "config"])
def test_scheduler_rejects_local_settings(tmp_path, compat_runtime, directory):
    python, _, env = compat_runtime
    folder = tmp_path / directory
    folder.mkdir(exist_ok=True)
    (folder / "airflow_local_settings.py").write_text(
        "def task_instance_mutation_hook(task_instance):\n    task_instance.queue = 'custom'\n"
    )
    result = subprocess.run(
        [python, "-m", "riir_airflow", "scheduler"],
        cwd=tmp_path,
        env=dict(env, AIRFLOW_HOME=str(tmp_path)),
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert result.returncode and "ValueError" in result.stderr, result.stderr


def test_mapped_snapshot(tmp_path, compat_runtime, migrated_db_factory):
    dags = tmp_path / "dags"
    dags.mkdir()
    # Install optional DAG dependencies separately from both Airflow runtimes.
    subprocess.run(
        [
            "uv",
            "pip",
            "install",
            "--target",
            tmp_path / "packages",
            "numpy",
            "pydantic>=2,<3",
        ],
        check=True,
        timeout=90,
    )
    source = dags / "mapped.py"
    expected = _mapped_snapshot(
        tmp_path / "stock", source, compat_runtime, migrated_db_factory, None
    )
    _mapped_snapshot(
        tmp_path / "compat", source, compat_runtime, migrated_db_factory, expected
    )


def _mapped_snapshot(tmp_path, source, compat_runtime, migrated_db_factory, reference):
    stock = reference is None
    python, _, env = compat_runtime
    database = migrated_db_factory.prepare(tmp_path, env)
    env = dict(
        env,
        AIRFLOW__CORE__DAGS_FOLDER=str(source.parent),
        PYTHONPATH=str(tmp_path.parent / "packages"),
    )
    source.write_text("""
import pendulum
from datetime import timedelta
from airflow.sdk import DAG, BaseOperator, CronTriggerTimetable, Param, TaskGroup, task
from airflow.sdk import Asset, task_group, LoopDecision
class Work(BaseOperator):
    template_fields = ("item",)
    def __init__(self, *, item=None, **kwargs):
        super().__init__(**kwargs)
        self.item = item
    def execute(self, context):
        return self.item

class Settings:
    def serialize(self):
        return {"flags": frozenset({"two", "one"})}

class Marker:
    pass

def notify(context):
    pass

with DAG("fields", schedule=None):
    origin = Work(task_id="origin")
    payload = {2: ({"z", "a", 3}, Settings()), "callbacks": [notify, Marker()],
               "refs": [origin.output["key"], "{{ ds }}", Param(2), Asset("s3://bucket/file")]}
    Work(task_id="consumer", item=payload)
    @task.python
    def consume(value):
        return value
    consume(payload)

with DAG("composite", schedule=CronTriggerTimetable("@daily", "UTC", interval=timedelta(hours=2)),
         start_date=pendulum.datetime(2025,1,1),
         params={"batch": Param(3, type="integer", minimum=1)},
         on_success_callback=notify) as composite:
    with TaskGroup("process"):
        @task(resources={"cpus":2,"ram":512}, on_failure_callback=notify,
              params={"labels": ["a","b"], "payload": {"__type": "customer"},
                      "optional": Param(None), "missing": Param()})
        def seed():
            return [{"__type":"customer","__class":"record"}]

        @task.python
        def transform(item):
            return item

        items = seed()
        Work.partial(task_id="apply", on_retry_callback=notify).expand(item=items)
        transform.expand(item=items)
        @task_group
        def slice_group(item):
            Work(task_id="read", item=item, inlets=[Asset("s3://bucket/input")],
                 outlets=[Asset("s3://bucket/output")])
        slice_group.expand(item=items)

def done():
    return LoopDecision(True)

from airflow.sdk.definitions.param import ParamsDict
params = ParamsDict({
    "missing": Param(type="string"),
    "config": Param(None, anyOf=[{"type":"null"}, {"type":"object",
                    "properties":{"ids":{"type":"array", "items":{"type":"integer"}}}}]),
})
with DAG("groups", schedule=None, params=params) as groups:
    origin = Work(task_id="origin")
    @task_group
    def batch(item):
        Work(task_id="read",item=item)
    @task_group
    def body():
        Work(task_id="step")
    with TaskGroup("outer"):
        batch.expand(item=origin.output) >> body.loop(max_iterations=3,until=done)
    batch.override(group_id="rows").expand_kwargs([{"item":"b"},{"item":"a"}])
    Work(task_id="end",item=groups.get_task("outer.body.step").output)
date = pendulum.datetime(2025,1,1)
detached = BaseOperator(task_id="detached", start_date=date)
with DAG("mapped",schedule=None, start_date=date) as dag:
    with TaskGroup("inputs"):
        up = BaseOperator(task_id="up", retries=2, resources={"cpus": 2}, inlets=[{"table":"orders"}],
                          outlets=[{"table":"summary"}])
    BaseOperator(task_id="work", executor_config={"upstream": up, "detached": detached})
    source = Work(task_id="source", item=[1, 2], executor="LocalExecutor", executor_config={"args":["a","b"]})
    mapped = Work.partial(task_id="consume", retries=2).expand(item=source.output)
    mapped >> Work.partial(task_id="end").expand_kwargs([{"item":3},{"item":4}])
    Work.partial(task_id="other").expand_kwargs((source.output,))
    Work.partial(task_id="ordered").expand(item=["a","b"])

from airflow.sdk import DeadlineAlert, DeadlineReference, SyncCallback
from airflow.triggers.base import StartTriggerArgs
from airflow.sdk.bases.operatorlink import BaseOperatorLink
from dateutil.relativedelta import relativedelta, MO

class Link(BaseOperatorLink):
    name = "audit"
    def get_link(self, operator, *, ti_key):
        return ""

class Deferred(Work):
    end_from_trigger = True
    operator_extra_links = (Link(),)
    start_trigger_args = StartTriggerArgs("a.b", "complete", {"key": 1}, None, timedelta(seconds=5))

import attrs
from decimal import Decimal
from typing import NamedTuple

import numpy as np
from pydantic import BaseModel

class Price(BaseModel):
    amount: Decimal

class Window(NamedTuple):
    start: int
    end: int

@attrs.define
class Rate:
    amount: Decimal

@attrs.define
class Options:
    __version__ = 7
    rate: Rate
    window: Window
    cache: int = attrs.field(init=False, default=9)

options = Options(Rate(Decimal("2.5")), Window(1, 4))
alert = DeadlineAlert(DeadlineReference.DAGRUN_LOGICAL_DATE, timedelta(hours=1),
                      SyncCallback("builtins.print", kwargs={"delay": timedelta(seconds=2), "options": options, "price": Price(amount="1.25"), "ratio": np.float64(1.5)}), name="test")
with DAG("limits", schedule=None, allowed_run_types=["manual"], access_control={"x": {"can_read"}},
         dagrun_timeout=timedelta(minutes=2), deadline=alert) as limits:
    Deferred(task_id="work", executor_config={"options": options, "alert": alert, "s": {2,1}, "param": Param(4),
        "delta": relativedelta(days=3, weekday=MO(2)), "key": KeyError("missing"),
        "zone": pendulum.timezone("Asia/Seoul")}, max_active_tis_per_dag=3)
    Deferred.partial(task_id="limited", max_active_tis_per_dagrun=2,
                     executor_config={"cpu":1}).expand(item=[1])
with DAG("no_tasks", schedule=None):
    pass
with DAG("owners", schedule=None, owner_links={"ops":"https://example.org"}):
    Work(task_id="default")
    Work(task_id="explicit", owner="ops")
with DAG("per_run", schedule=None, access_control={}) as per_run:
    Work.partial(task_id="limit", max_active_tis_per_dagrun=2).expand(item=[1])
""")
    command = (
        [sys.executable, "-m", "airflow", "dag-processor", "--num-runs", "1"]
        if stock
        else [python, "-m", "riir_airflow", "dag-processor"]
    )

    def refresh():
        subprocess.run(
            command,
            cwd=tmp_path,
            env=dict(
                env, AIRFLOW_HOME=str(tmp_path), AIRFLOW__CORE__LOAD_EXAMPLES="False"
            ),
            check=True,
            timeout=90,
        )
        with closing(sqlite3.connect(database)) as db:
            assert not db.execute("SELECT stacktrace FROM import_error").fetchall()
            [(raw,)] = db.execute(
                "SELECT data FROM serialized_dag WHERE dag_id='mapped'"
            ).fetchall()
        payload = json.loads(raw)
        assert payload["__version"] == 3
        tasks = {t["__var"]["task_id"]: t["__var"] for t in payload["dag"]["tasks"]}
        return tasks

    def constraints():
        with closing(sqlite3.connect(database)) as db:
            assert dict(
                db.execute(
                    "SELECT dag_id,has_task_concurrency_limits FROM dag WHERE dag_id IN ('limits','per_run','mapped')"
                )
            ) == {"limits": 1, "per_run": 1, "mapped": 0}
            assert dict(
                db.execute(
                    "SELECT dag_id,owners FROM dag WHERE dag_id IN ('no_tasks','owners')"
                )
            ) == {"no_tasks": "airflow", "owners": "ops"}
            assert db.execute(
                "SELECT owner,link FROM dag_owner_attributes WHERE dag_id='owners'"
            ).fetchall() == [("ops", "https://example.org")]
            empty = db.execute(
                "SELECT data FROM serialized_dag WHERE dag_id='per_run'"
            ).fetchone()[0]
            assert json.loads(empty)["dag"]["access_control"] == {
                "__type": "dict",
                "__var": {},
            }
            [(raw, digest, allowed, deadline, alert_id, ref, interval, callback)] = (
                db.execute("""
                SELECT s.data,s.dag_hash,d.allowed_run_types,d.deadline,a.id,a.reference,a.interval,a.callback_def
                FROM dag d JOIN serialized_dag s USING(dag_id)
                JOIN deadline_alert a ON a.serialized_dag_id=s.id WHERE d.dag_id='limits'""").fetchall()
            )
        payload = json.loads(raw)
        assert payload["__version"] == 3
        definition = payload["dag"]
        assert definition["dagrun_timeout"] == 120
        assert definition["allowed_run_types"] == json.loads(allowed) == ["manual"]
        assert definition["access_control"]["__var"]["x"]["__var"]["DAGs"] == {
            "__type": "set",
            "__var": ["can_read"],
        }
        assert definition["deadline"] == [str(UUID(alert_id))]
        assert json.loads(deadline) == [
            dict(
                name="test",
                reference=json.loads(ref),
                interval=json.loads(interval),
                callback=json.loads(callback),
            )
        ]
        assert json.loads(interval) == {
            "__classname__": "datetime.timedelta",
            "__version__": 2,
            "__data__": 3600,
        }
        fields = json.loads(callback)["__data__"]
        options = fields["kwargs"]["options"]
        module, name = options["__classname__"].rsplit(".", 1)
        assert name == "Options" and options["__version__"] == 7
        assert options["__data__"] == {
            "rate": {
                "__classname__": f"{module}.Rate",
                "__version__": 0,
                "__data__": {
                    "amount": {
                        "__classname__": "decimal.Decimal",
                        "__version__": 1,
                        "__data__": 2.5,
                    }
                },
            },
            "window": {
                "__classname__": "builtins.tuple",
                "__version__": 1,
                "__data__": [1, 4],
            },
        }
        assert fields == {
            "path": "builtins.print",
            "kwargs": {
                "options": options,
                "price": {
                    "__classname__": f"{module}.Price",
                    "__version__": 1,
                    "__data__": {"amount": "1.25"},
                },
                "ratio": {
                    "__classname__": "numpy.float64",
                    "__version__": 1,
                    "__data__": 1.5,
                },
                "delay": {
                    "__classname__": "datetime.timedelta",
                    "__version__": 2,
                    "__data__": 2,
                },
            },
            "executor": None,
        }
        ops = {t["__var"]["task_id"]: t["__var"] for t in definition["tasks"]}
        assert ops["work"]["max_active_tis_per_dag"] == 3
        assert ops["work"]["executor_config"]["__var"]["s"] == {
            "__type": "set",
            "__var": [1, 2],
        }
        config = ops["work"]["executor_config"]["__var"]
        assert config["options"].startswith("Options(")
        assert config["alert"]["__var"]["callback"] == json.loads(callback)
        assert config["param"]["__var"]["default"] == 4
        assert config["delta"] == {
            "__type": "relativedelta",
            "__var": {"days": 3, "weekday": [0, 2]},
        }
        assert config["zone"] == {"__type": "timezone", "__var": "Asia/Seoul"}
        assert config["key"]["__var"]["__var"]["exc_cls_name"] == "KeyError"
        assert ops["work"]["_operator_extra_links"] == {"audit": "_link_Link"}
        partial = ops["limited"]["partial_kwargs"]
        assert partial["max_active_tis_per_dagrun"] == 2
        assert partial["executor_config"] == {"__type": "dict", "__var": {"cpu": 1}}
        for op in ops.values():
            assert op["start_trigger_args"] == dict(
                __type="START_TRIGGER_ARGS",
                trigger_cls="a.b",
                next_method="complete",
                trigger_kwargs={"__type": "dict", "__var": {"key": 1}},
                next_kwargs=None,
                timeout=5,
            )
        return digest, alert_id

    tasks = refresh()
    original = constraints()
    config = tasks["work"]["executor_config"]["__var"]
    assert config["detached"]["__var"]["start_date"] == 1735689600
    nested = config["upstream"]
    assert "start_date" not in nested["__var"]
    assert nested == {"__type": "operator", "__var": tasks["inputs.up"]}
    assert tasks["source"]["executor"] == "LocalExecutor"
    with closing(sqlite3.connect(database)) as db:
        snapshots = {}
        for dag_id, raw, digest, *metadata in db.execute("""
            SELECT d.dag_id,s.data,s.dag_hash,v.version_number,v.bundle_name,v.bundle_version,
                   c.source_code_hash,d.relative_fileloc,d.owners,d.dag_display_name,
                   d.timetable_type,d.timetable_summary,d.timetable_description,
                   d.timetable_partitioned,d.timetable_periodic,d.timetable_asset_gated,
                   d.max_active_tasks,d.max_active_runs,d.max_consecutive_failed_dag_runs,
                   d.has_task_concurrency_limits,d.fail_fast,d.is_paused,d.is_stale
            FROM dag d JOIN dag_version v USING(dag_id)
            JOIN serialized_dag s ON s.dag_version_id=v.id AND s.dag_id=d.dag_id
            JOIN dag_code c ON c.dag_version_id=v.id AND c.dag_id=d.dag_id
        """):
            data = json.loads(raw)
            assert data["__version"] == 3 and metadata[0] == 1
            for task in data["dag"]["tasks"]:
                task["__var"].get("downstream_task_ids", []).sort()
            if dag_id == "limits":
                # Each database generates its own deadline UUID, included in its hash.
                assert data["dag"].pop("deadline") == [str(UUID(original[1]))]
                digest = None
            assert dag_id not in snapshots
            snapshots[dag_id] = data, digest, metadata
        assert set(snapshots) == {
            "composite",
            "fields",
            "mapped",
            "groups",
            "limits",
            "per_run",
            "no_tasks",
            "owners",
        }
        if not stock:
            for dag_id, (data, digest, metadata) in snapshots.items():
                expected_data, expected_digest, expected_metadata = reference[dag_id]
                assert data == expected_data, dag_id
                assert digest == expected_digest, dag_id
                assert metadata == expected_metadata, dag_id
    assert tasks["source"]["executor_config"]["__var"]["args"] == ["a", "b"]
    assert set(tasks["source"]["downstream_task_ids"]) == {"consume", "other"}
    assert tasks["other"]["expand_input"] == {
        "type": "list-of-dicts",
        "value": {
            "__type": "tuple",
            "__var": [
                {
                    "__type": "xcomref",
                    "__var": {"task_id": "source", "key": "return_value"},
                }
            ],
        },
    }
    assert tasks["consume"]["downstream_task_ids"] == ["end"]
    assert tasks["consume"]["partial_kwargs"] == {
        "retries": 2,
        "retry_delay": {"__type": "timedelta", "__var": 300},
    }
    for key in ("consume", "end"):
        assert tasks[key]["_is_mapped"] is True
        assert tasks[key]["_expand_input_attr"] == "expand_input"
        assert tasks[key]["_disallow_kwargs_override"] is (key == "end")
    assert tasks["consume"]["expand_input"] == {
        "type": "dict-of-lists",
        "value": {
            "__type": "dict",
            "__var": {
                "item": {
                    "__type": "xcomref",
                    "__var": {"task_id": "source", "key": "return_value"},
                }
            },
        },
    }
    assert tasks["end"]["expand_input"] == {
        "type": "list-of-dicts",
        "value": [{"__type": "dict", "__var": {"item": i}} for i in (3, 4)],
    }
    assert tasks["ordered"]["expand_input"]["value"]["__var"]["item"] == ["a", "b"]
    if not stock:
        source.write_text(
            source.read_text().replace('"args":["a","b"]', '"args":["b","a"]', 1)
        )
        assert refresh()["source"]["executor_config"]["__var"]["args"] == ["b", "a"]
        source.write_text(source.read_text().replace('"a","b"', '"b","a"'))
        assert refresh()["ordered"]["expand_input"]["value"]["__var"]["item"] == [
            "b",
            "a",
        ]

    # Reparse in a fresh process, with a new hash seed and new object identities.
    refresh()
    with closing(sqlite3.connect(database)) as db:
        [(raw, digest)] = db.execute(
            "SELECT data,dag_hash FROM serialized_dag WHERE dag_id='fields'"
        ).fetchall()
        assert digest == snapshots["fields"][1]
        stored = {
            t["__var"]["task_id"]: t["__var"] for t in json.loads(raw)["dag"]["tasks"]
        }
        payload = stored["consumer"]["item"]
        assert stored["consume"]["op_args"] == [payload]
        assert payload["2"] == [[3, "a", "z"], {"flags": ["one", "two"]}]
        assert payload["refs"][2]["value"] == 2

    # Both processors must produce rows that the stock scheduler can use without source.
    source.unlink()
    assert constraints() == original
    with closing(sqlite3.connect(database)) as db:
        [(raw,)] = db.execute(
            "SELECT data FROM serialized_dag WHERE dag_id='composite'"
        ).fetchall()
        payload = json.loads(raw)
        assert payload["__version"] == 3
        dag = payload["dag"]
        group_dag = json.loads(
            db.execute(
                "SELECT data FROM serialized_dag WHERE dag_id='groups'"
            ).fetchone()[0]
        )["dag"]
        root = group_dag["task_group"]["children"]
        nested = root["outer"][1]["children"]
        batch = nested["outer.batch"][1]
        assert (
            batch["expand_input"]["value"]["__var"]["item"]["__var"]["task_id"]
            == "origin"
        )
        assert batch["downstream_group_ids"] == ["outer.body"]
        assert root["rows"][1]["expand_input"]["type"] == "list-of-dicts"
        assert nested["outer.body"][1]["loop"] == dict(
            max_iterations=3,
            has_until=True,
            terminal_task_id="outer.body.step",
            gate_task_id="outer.body.done",
        )
        members = {t["__var"]["task_id"]: t["__var"] for t in group_dag["tasks"]}
        assert members["outer.body.done"]["downstream_task_ids"] == ["end"]
        assert members["outer.batch.read"]["_needs_expansion"]
        assert dag["has_on_success_callback"] is True
        batch = {
            "__class": "airflow.sdk.definitions.param.Param",
            "default": 3,
            "description": None,
            "source": None,
            "schema": {"__type": "dict", "__var": {"type": "integer", "minimum": 1}},
        }
        assert dag["params"] == [["batch", batch]]
        tasks = {t["__var"]["task_id"]: t["__var"] for t in dag["tasks"]}
        seed, apply = tasks["process.seed"], tasks["process.apply"]
        assert seed["has_on_failure_callback"] is True
        assert seed["resources"]["cpus"]["qty"] == 2
        assert seed["resources"]["ram"]["qty"] == 512
        assert (
            seed["params"][:1]
            == apply["params"]
            == [["batch", dict(batch, source="dag")]]
        )
        assert dict(seed["params"])["payload"]["default"] == {
            "__type": "dict",
            "__var": {"__type": "customer"},
        }
        labels = dict(seed["params"])["labels"]
        assert labels["source"] == "task"
        assert labels["default"] == (["a", "b"] if stock else ["b", "a"])
        assert apply["partial_kwargs"]["has_on_retry_callback"] is True
        assert (
            apply["expand_input"]["value"]["__var"]["item"]["__var"]["task_id"]
            == "process.seed"
        )
        transform = tasks["process.transform"]
        for decorated in (seed, transform):
            assert decorated["task_type"] == "_PythonDecoratedOperator"
            assert decorated["_operator_name"] == "@task"
            assert (
                decorated["_task_module"]
                == "airflow.providers.standard.decorators.python"
            )
            assert decorated["ui_color"] == "#ffefeb"
        assert transform["python_callable_name"] == "transform"
        assert transform["op_kwargs_expand_input"] == apply["expand_input"]
        db.execute("UPDATE dag SET is_paused=0 WHERE dag_id='composite'")
        db.execute("UPDATE slot_pool SET slots=0 WHERE pool='default_pool'")
        db.commit()
        native = tmp_path / "native.db"
        with closing(sqlite3.connect(native)) as copy:
            db.backup(copy)
        subprocess.run(
            [sys.executable, "-m", "airflow", "scheduler", "--num-runs", "1"],
            env=dict(
                env,
                AIRFLOW_HOME=str(tmp_path),
                AIRFLOW__CORE__LOAD_EXAMPLES="False",
                AIRFLOW__CORE__EXECUTOR="LocalExecutor",
                AIRFLOW__CORE__PARALLELISM="1",
            ),
            cwd=tmp_path,
            check=True,
            timeout=90,
        )
        assert db.execute(
            """SELECT task_id,state FROM task_instance
               WHERE dag_id='composite' ORDER BY task_id"""
        ).fetchall() == [
            ("process.apply", None),
            ("process.seed", "scheduled"),
            ("process.slice_group.read", None),
            ("process.transform", None),
        ]
        query = """SELECT task_id,t.state,region_index,max_tries,queue,pool,pool_slots,
                       priority_weight,operator,custom_operator_name,task_display_name,
                       is_stub,r.run_id,r.logical_date,r.data_interval_start,r.data_interval_end,
                       r.run_after,r.created_dag_version_id,t.dag_version_id
                   FROM task_instance t JOIN dag_run r USING(dag_id,run_id)
                   WHERE dag_id='composite' ORDER BY task_id"""
        expected = db.execute(query).fetchall()
        assert [(row[0], row[8], row[9]) for row in expected] == [
            ("process.apply", "Work", "Work"),
            ("process.seed", "_PythonDecoratedOperator", "@task"),
            ("process.slice_group.read", "Work", "Work"),
            ("process.transform", "_PythonDecoratedOperator", "@task"),
        ]

    runtime = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{native}",
    )
    log = tmp_path / "native.log"
    with (
        closing(sqlite3.connect(native)) as db,
        log.open("w") as output,
        subprocess.Popen(
            [python, "-m", "riir_airflow", "scheduler"],
            env=runtime,
            cwd=tmp_path,
            stdout=output,
            stderr=subprocess.STDOUT,
        ) as scheduler,
    ):
        try:
            deadline = time.monotonic() + 60
            while not db.execute(
                "SELECT 1 FROM task_instance WHERE state='scheduled'"
            ).fetchone():
                assert scheduler.poll() is None and time.monotonic() < deadline, (
                    log.read_text()
                )
            assert db.execute(query).fetchall() == expected
        finally:
            scheduler.terminate()
            assert scheduler.wait(timeout=15) == 0, log.read_text()

    # A fresh scheduler must reject an unrecognized serialized mapping object.
    if not stock:
        with closing(sqlite3.connect(native)) as db:
            apply["expand_input"]["value"]["__var"]["item"]["__type"] = "unknown"
            db.execute(
                "UPDATE serialized_dag SET data=? WHERE dag_id='composite'",
                (json.dumps(payload),),
            )
            db.commit()
            result = subprocess.run(
                [python, "-m", "riir_airflow", "scheduler"],
                env=runtime,
                cwd=tmp_path,
                capture_output=True,
                text=True,
                timeout=30,
            )
            assert result.returncode != 0 and "ValueError" in result.stderr
            assert db.execute(query).fetchall() == expected
    return snapshots


def test_snapshot_compression(tmp_path, compat_runtime, migrated_db_factory):
    python, _, env = compat_runtime
    dags = tmp_path / "dags"
    dags.mkdir()
    source = dags / "compression.py"
    results = []
    for name, command in [
        (
            "stock",
            [sys.executable, "-m", "airflow", "dag-processor", "--num-runs", "1"],
        ),
        ("compat", [python, "-m", "riir_airflow", "dag-processor"]),
    ]:
        home = tmp_path / name
        database = migrated_db_factory.prepare(home, env)
        snapshots = []
        with closing(sqlite3.connect(database)) as db:
            for description, compress in [
                ("one", False),
                ("second", True),
                ("second", False),
                ("third", False),
            ]:
                source.write_text(f"""
from airflow.sdk import DAG, BaseOperator
class Work(BaseOperator):
    def execute(self, context):
        pass
with DAG("compression", schedule=None, description={description!r}):
    Work(task_id="work")
""")
                subprocess.run(
                    command,
                    cwd=home,
                    env=dict(
                        env,
                        AIRFLOW_HOME=str(home),
                        AIRFLOW__CORE__DAGS_FOLDER=str(dags),
                        AIRFLOW__CORE__LOAD_EXAMPLES="False",
                        AIRFLOW__CORE__MIN_SERIALIZED_DAG_UPDATE_INTERVAL="0",
                        AIRFLOW__CORE__COMPRESS_SERIALIZED_DAGS=str(compress),
                    ),
                    check=True,
                    timeout=90,
                )
                rows = db.execute("""SELECT version_number,dag_hash,data,data_compressed
                    FROM serialized_dag s JOIN dag_version v ON s.dag_version_id=v.id
                    WHERE s.dag_id='compression' ORDER BY version_number""").fetchall()
                version, digest, raw, blob = rows[-1]
                data = json.loads(zlib.decompress(blob) if blob else raw)
                assert (
                    data["__version"] == 3 and data["dag"]["description"] == description
                )
                snapshots.append(
                    (version, digest, raw if blob else None, blob is not None, data)
                )
                if compress:
                    db.execute(
                        """INSERT INTO dag_run(dag_id,run_id,run_type,run_after) VALUES ('compression','used','manual',CURRENT_TIMESTAMP)"""
                    )
                    db.execute("""INSERT INTO task_instance
                        (id,dag_id,run_id,task_id,try_number,pool,pool_slots,dag_version_id)
                        SELECT id,dag_id,'used','work',1,'default_pool',1,id FROM dag_version
                        WHERE dag_id='compression'""")
                    db.commit()
                    original = rows[0]
                elif len(snapshots) > 2:
                    assert rows[0] == original
        assert [(v, raw, blob) for v, _, raw, blob, _ in snapshots] == [
            (1, None, False),
            (1, "null", True),
            (1, "null", True),
            (2, None, False),
        ]
        results.append(snapshots)
    assert results[0] == results[1]
