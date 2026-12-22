"""Verify ASGI executor task retries against Airflow 3.4 SQLite state transitions."""

import os
import sqlite3
from contextlib import closing
from pathlib import Path

import airflow
import pytest

from ._compat import BASELINE_AIRFLOW_VERSION
from .probes.support import execution_api, process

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

    dag_log = home / "dag.log"
    with (
        execution_api(home, env),
        process([str(dag)], dag_log, env=env, cwd=home) as run,
    ):
        assert run.wait(timeout=90) == 0, dag_log.read_text()

    with closing(sqlite3.connect(database)) as db:
        states = db.execute(
            "SELECT try_number, state FROM task_instance "
            "WHERE dag_id = 'retry_probe' AND working_set IS TRUE"
        ).fetchall()
        dag_states = db.execute(
            "SELECT state FROM dag_run WHERE dag_id = 'retry_probe'"
        ).fetchall()
    executions = attempts.read_text().splitlines() if attempts.exists() else []
    return states, dag_states, executions


def test_asgi_executor_retry_keeps_airflow_states(tmp_path, migrated_db_factory):
    assert airflow.__version__ == BASELINE_AIRFLOW_VERSION
    result = _run_retry_dag(
        tmp_path / "asgi",
        "riir_airflow.executors.asgi_executor.AsgiExecutor",
        migrated_db_factory,
    )
    expected = (
        [(2, "success")],
        [("success",)],
        ["1", "2"],
    )
    assert result == expected


def test_native_outcome_status_and_retry(tmp_path, migrated_db_factory):
    import subprocess
    import sys

    env = dict(
        os.environ,
        AIRFLOW__WORKERS__EXECUTION_API_RETRIES="3",
        AIRFLOW__WORKERS__EXECUTION_API_RETRY_WAIT_MIN="0",
        AIRFLOW__WORKERS__EXECUTION_API_RETRY_WAIT_MAX="0",
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            """
import io
import logging
import sys
from types import SimpleNamespace
from uuid import uuid4

import pytest
from riir_airflow._task_runtime import OutcomeClient
from airflow.sdk.api.client import ServerResponseError

workload = SimpleNamespace(token="test", ti=SimpleNamespace(id=uuid4()))
path = f"task-instances/{workload.ti.id}/state"
body = '{"state":"failed","end_date":"2026-01-01T00:00:00Z","rendered_map_index":null}'
server = "http://127.0.0.1:1/"

warnings = io.StringIO()
logging.getLogger().addHandler(logging.StreamHandler(warnings))
with OutcomeClient(sys.argv[1], "stale", workload, server) as client:
    with pytest.raises(ServerResponseError) as conflict:
        client.request("PATCH", path, content=body)
    assert conflict.value.response.status_code == 409
    assert conflict.value.detail == {"reason": "invalid_state"}
    assert "HTTP 503" not in warnings.getvalue()

# An empty database cannot commit an outcome. Count emitted retry warnings
# independently for the default and single-attempt requests.
with OutcomeClient(sys.argv[2], "missing", workload, server) as client:
    for options, expected in [({}, 2), ({"retry": False}, 0)]:
        warnings.seek(0)
        warnings.truncate()
        with pytest.raises(Exception) as failure:
            client.request("PATCH", path, content=body, **options)
        assert failure.value.response.status_code == 503
        assert warnings.getvalue().count("HTTP 503") == expected
""",
            str(database),
            str(tmp_path / "empty.db"),
        ],
        env=env,
        capture_output=True,
        text=True,
        timeout=90,
    )
    assert result.returncode == 0, result.stdout + result.stderr
