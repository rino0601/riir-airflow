"""Verify ASGI executor task retries against Airflow 3.4 SQLite state transitions."""

import json
import os
import signal
import socket
import sqlite3
import subprocess
import sys
import time
from contextlib import closing, contextmanager
from pathlib import Path
from types import SimpleNamespace
from uuid import UUID

import airflow
import httpx
import pytest
from riir_airflow import _lowlevel, _task_runtime

from ._compat import BASELINE_AIRFLOW_VERSION

pytestmark = pytest.mark.differential

_RETRY_DAG = """\
import multiprocessing
import os
from pathlib import Path

from airflow.sdk import DAG, get_current_context, task

with DAG("retry_probe", schedule=None) as dag:
    @task(retries=1, retry_delay=0)
    def retry_once():
        attempt = get_current_context()["ti"].try_number
        with Path(os.environ["RETRY_PROBE_ATTEMPTS"]).open("a") as attempts:
            attempts.write(f"{attempt}\\n")
        if attempt == 1:
            raise RuntimeError("Intentional first-attempt failure")

    retry_once()

if __name__ == "__main__":
    multiprocessing.set_start_method("spawn")
    dag.test(use_executor=True)
"""

_EXECUTION_API = """\
import sys

import uvicorn
from airflow.api_fastapi.app import create_app

uvicorn.run(create_app(apps="execution"), fd=int(sys.argv[1]))
"""


@contextmanager
def _process(args, log, *, env, cwd, pass_fds=()):
    with (
        log.open("w") as output,
        subprocess.Popen(
            [sys.executable, *args],
            stdout=output,
            stderr=subprocess.STDOUT,
            env=env,
            cwd=cwd,
            start_new_session=True,
            pass_fds=pass_fds,
        ) as process,
    ):
        try:
            yield process
        finally:
            try:
                os.killpg(process.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()


def _wait_for_api(process, port, log):
    deadline = time.monotonic() + 60
    with httpx.Client(timeout=1, trust_env=False) as client:
        while process.poll() is None and time.monotonic() < deadline:
            try:
                if client.get(f"http://127.0.0.1:{port}/openapi.json").is_success:
                    return
            except httpx.TransportError:
                pass
            time.sleep(0.1)
    pytest.fail(f"Execution API did not start:\n{log.read_text()}")


def _run_retry_dag(home: Path, executor: str, db_factory):
    dags = home / "dags"
    dags.mkdir(parents=True)
    dag = dags / "retry_probe.py"
    dag.write_text(_RETRY_DAG)
    database = home / "airflow.db"
    attempts = home / "attempts.txt"
    # The run starts with settings and schema independent of local Airflow config.
    env = {
        name: value
        for name, value in os.environ.items()
        if not name.startswith("AIRFLOW")
    }
    env.update(
        AIRFLOW_HOME=str(home),
        AIRFLOW__CORE__DAGS_FOLDER=str(dags),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__CORE__EXECUTOR=executor,
        AIRFLOW__CORE__PARALLELISM="1",
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{database}",
        AIRFLOW__API_AUTH__JWT_SECRET="retry-probe-test-secret-" * 3,
        RETRY_PROBE_ATTEMPTS=str(attempts),
    )
    database = db_factory.prepare(home, env)

    # Record even a zero-delay retry's transient state without polling SQLite.
    with closing(sqlite3.connect(database)) as db:
        db.executescript("""
            CREATE TABLE retry_probe_states (attempt INTEGER, state TEXT);
            CREATE TRIGGER observe_retry_probe AFTER UPDATE OF state ON task_instance
            WHEN NEW.dag_id = 'retry_probe'
                AND OLD.state IS NOT NEW.state
                AND NEW.state IN ('running', 'up_for_retry', 'success', 'failed')
            BEGIN
                INSERT INTO retry_probe_states VALUES (NEW.try_number, NEW.state);
            END;
        """)

    api_log = home / "api.log"
    dag_log = home / "dag.log"
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
        env["AIRFLOW__CORE__EXECUTION_API_SERVER_URL"] = (
            f"http://127.0.0.1:{port}/execution/"
        )
        with _process(
            ["-c", _EXECUTION_API, str(listener.fileno())],
            api_log,
            env=env,
            cwd=home,
            pass_fds=(listener.fileno(),),
        ) as api:
            _wait_for_api(api, port, api_log)
            with _process([str(dag)], dag_log, env=env, cwd=home) as run:
                try:
                    returncode = run.wait(timeout=90)
                except subprocess.TimeoutExpired:
                    pytest.fail(
                        f"DAG did not finish:\n{dag_log.read_text()}\n{api_log.read_text()}"
                    )
                assert returncode == 0, dag_log.read_text() + api_log.read_text()

    with closing(sqlite3.connect(database)) as db:
        states = db.execute(
            "SELECT attempt, state FROM retry_probe_states ORDER BY rowid"
        ).fetchall()
        dag_states = db.execute(
            "SELECT state FROM dag_run WHERE dag_id = 'retry_probe'"
        ).fetchall()
    executions = attempts.read_text().splitlines() if attempts.exists() else []
    return states, dag_states, executions


def test_asgi_executor_retry_keeps_airflow_states(tmp_path, migrated_db_factory):
    assert airflow.__version__ == BASELINE_AIRFLOW_VERSION
    states = _run_retry_dag(
        tmp_path / "asgi",
        "riir_airflow.executors.asgi_executor.AsgiExecutor",
        migrated_db_factory,
    )
    expected = (
        [
            (1, "running"),
            (1, "up_for_retry"),
            (1, "failed"),
            (2, "running"),
            (2, "success"),
        ],
        [("success",)],
        ["1", "2"],
    )
    assert states == expected


_NATIVE_CHILD = """\
import sys

from riir_airflow import _lowlevel

assert _lowlevel.register_attempt(sys.argv[1], sys.argv[2])
print('ready', flush=True)
sys.stdin.buffer.read(1)
"""


def _seed_native_attempt(database, run_id, generation, state):
    attempt = "64a72def22874711a9ee11aa441121f4"
    now = "2026-01-01 00:00:00.000000"
    with sqlite3.connect(database) as db:
        db.execute(
            "INSERT INTO dag (dag_id, is_paused, is_stale, bundle_name, timetable_type, "
            "partition_mapper_info, owners, max_active_tasks, max_active_runs, "
            "max_consecutive_failed_dag_runs, has_task_concurrency_limits) "
            "VALUES ('native_probe', 0, 0, 'bundle', 'CronTriggerTimetable', '', "
            "'owner', 1, 1, 0, 0)"
        )
        db.execute(
            "INSERT INTO dag_run (dag_id, run_id, state, run_type, run_after) "
            "VALUES ('native_probe', ?, 'running', 'manual', ?)",
            (run_id, now),
        )
        db.execute(
            "INSERT INTO job (id, job_type, state, latest_heartbeat) "
            "VALUES (1, 'SchedulerJob', 'failed', ?)",
            (now,),
        )
        db.execute(
            "INSERT INTO task_instance (id, task_id, dag_id, run_id, try_number, "
            "working_set, state, pool, pool_slots, queue, priority_weight, operator, "
            "queued_by_job_id, external_executor_id, start_date, updated_at) "
            "VALUES (?, 'work', 'native_probe', ?, 1, 1, ?, 'default_pool', 1, "
            "'default', 1, 'PythonOperator', 1, ?, ?, ?)",
            (attempt, run_id, state, generation, now, now),
        )
        db.execute(
            "INSERT INTO log (dttm, event, task_instance_id, task_id, dag_id, run_id, "
            "map_index, try_number, extra) "
            "VALUES (?, 'queued', ?, 'work', 'native_probe', ?, -1, 1, ?)",
            (
                now,
                attempt,
                run_id,
                json.dumps({"executor_id": generation, "job_id": 1}),
            ),
        )
    return attempt


def _current_supervisor_identity(database, generation, attempt):
    boot = Path("/proc/sys/kernel/random/boot_id").read_text()
    start = Path(f"/proc/{os.getpid()}/stat").read_text().rsplit(")", 1)[1].split()[19]
    with sqlite3.connect(database) as db:
        db.execute(
            "UPDATE log SET extra = json_set(extra, '$.boot_id', ?, '$.process_start', ?) "
            "WHERE task_instance_id = ? AND event = 'queued' "
            "AND json_extract(extra, '$.executor_id') = ?",
            (boot, start, attempt, generation),
        )


def _outcome(database, generation, attempt, state):
    workload = SimpleNamespace(
        token="native-recovery-test-token",
        ti=SimpleNamespace(id=UUID(hex=attempt)),
    )
    with _task_runtime.OutcomeClient(
        str(database), generation, workload, "http://127.0.0.1:1/execution/"
    ) as client:
        return client._outcome(
            "PATCH",
            client.state_path,
            json.dumps({"state": state, "end_date": "2026-01-01T00:00:01Z"}),
        )


def test_native_outcome_receipt_fences_duplicate_and_stale_reports(
    tmp_path, migrated_db_factory
):
    database = migrated_db_factory.prepare(tmp_path / "fence", {})
    generation = "native-fence-generation"
    attempt = _seed_native_attempt(database, "fence", generation, "running")
    _current_supervisor_identity(database, generation, attempt)

    assert _outcome(database, generation, attempt, "success") == 204
    assert _outcome(database, generation, attempt, "success") == 204
    assert _outcome(database, generation, attempt, "failed") == 409
    assert _outcome(database, "stale-generation", attempt, "success") == 409

    with closing(sqlite3.connect(database)) as db:
        assert db.execute(
            "SELECT state FROM task_instance WHERE id = ?", (attempt,)
        ).fetchone() == ("success",)
        assert db.execute(
            "SELECT count(*) FROM log WHERE task_instance_id = ? AND event = 'success' "
            "AND json_extract(extra, '$.executor_id') = ?",
            (attempt, generation),
        ).fetchone() == (1,)


def test_native_recovery_keeps_live_group_and_fences_late_report(
    tmp_path, migrated_db_factory
):
    database = migrated_db_factory.prepare(tmp_path / "recovery", {})
    generation = "native-recovery-generation"
    attempt = _seed_native_attempt(database, "recovery", generation, "queued")
    native = _lowlevel.NativeScheduler(str(database))
    stale_before = "2000-01-01 00:00:00.000000"
    child = subprocess.Popen(
        [sys.executable, "-c", _NATIVE_CHILD, str(database), generation],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        start_new_session=True,
    )
    try:
        assert child.stdout.readline().strip() == "ready"
        assert native.recover_queued_workloads(object(), 2, 1, stale_before) == 0
        with closing(sqlite3.connect(database)) as db:
            assert db.execute(
                "SELECT state, external_executor_id, queued_by_job_id "
                "FROM task_instance WHERE id = ?",
                (attempt,),
            ).fetchone() == ("queued", generation, 1)
            assert db.execute(
                "SELECT count(*) FROM log WHERE task_instance_id = ? AND event = 'queued'",
                (attempt,),
            ).fetchone() == (1,)
    finally:
        try:
            os.killpg(child.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        child.wait(timeout=10)

    assert native.recover_queued_workloads(object(), 2, 1, stale_before) == 0
    with closing(sqlite3.connect(database)) as db:
        assert db.execute(
            "SELECT state, external_executor_id, queued_by_job_id "
            "FROM task_instance WHERE id = ?",
            (attempt,),
        ).fetchone() == ("scheduled", None, None)

    _current_supervisor_identity(database, generation, attempt)
    assert _outcome(database, generation, attempt, "success") == 409
    with closing(sqlite3.connect(database)) as db:
        assert db.execute(
            "SELECT count(*) FROM log WHERE task_instance_id = ? AND event = 'success'",
            (attempt,),
        ).fetchone() == (0,)
