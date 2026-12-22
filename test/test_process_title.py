"""Black-box checks of the supervisor process title on Linux."""

import base64
import json
import os
import sqlite3
import subprocess
import sys
import uuid
from contextlib import closing
from pathlib import Path

import airflow
import pytest

from ._compat import BASELINE_AIRFLOW_VERSION
from .probes.support import execution_api, process

ROOT = Path(__file__).resolve().parents[1]

pytestmark = pytest.mark.skipif(
    not sys.platform.startswith("linux"),
    reason="process title is observed through /proc on Linux",
)

_TITLE_DAG = """\
import base64
import json
import os
from pathlib import Path

from airflow.sdk import DAG, task

os.putenv("RIIR_PROCTITLE_LIVE", "live-value")

with DAG("title_probe", schedule=None) as dag:
    @task
    def read_parent_title():
        cmdline = Path(f"/proc/{os.getppid()}/cmdline").read_bytes()
        Path(os.environ["TITLE_PROBE_OUTPUT"]).write_text(
            json.dumps(
                {
                    "cmdline": base64.b64encode(cmdline).decode(),
                    "live_env": os.environ.get("RIIR_PROCTITLE_LIVE"),
                }
            )
        )

    read_parent_title()

if __name__ == "__main__":
    import multiprocessing

    multiprocessing.set_start_method("spawn")
    dag.test(use_executor=True)
"""


@pytest.mark.parametrize("case", ["default", "custom", "env"])
def test_supervisor_process_title(tmp_path, case):
    output = tmp_path / f"{case}.json"
    result = subprocess.run(
        [sys.executable, "-m", "test.probes.process_title", case, str(output)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    observed = json.loads(output.read_text())
    title = observed["title"].encode()
    cmdline = base64.b64decode(observed["cmdline"])
    assert "dag_path is required" in observed["error"]
    assert cmdline[: len(title) + 1] == title + b"\0"
    if case == "custom":
        assert title == b"L" * 500
    else:
        assert title.startswith(b"airflow supervisor: ")
    assert observed["comm_before"] == observed["comm_after"]
    assert observed["env_ok"] is True


def test_real_workload_observes_supervisor_title(tmp_path, migrated_db_factory):
    assert airflow.__version__ == BASELINE_AIRFLOW_VERSION
    home = tmp_path / "asgi"
    dags = home / "dags"
    dags.mkdir(parents=True)
    (dags / "title_probe.py").write_text(_TITLE_DAG)
    database = home / "airflow.db"
    output = home / "observed.json"
    env = {
        name: value
        for name, value in os.environ.items()
        if not name.startswith("AIRFLOW")
    }
    env.update(
        AIRFLOW_HOME=str(home),
        AIRFLOW__CORE__DAGS_FOLDER=str(dags),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__CORE__EXECUTOR="riir_airflow.executors.asgi_executor.AsgiExecutor",
        AIRFLOW__CORE__PARALLELISM="1",
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{database}",
        AIRFLOW__API_AUTH__JWT_SECRET="title-probe-test-secret-" * 3,
        TITLE_PROBE_OUTPUT=str(output),
    )
    database = migrated_db_factory.prepare(home, env)
    dag_log = home / "dag.log"
    with (
        execution_api(home, env),
        process([str(dags / "title_probe.py")], dag_log, env=env, cwd=home) as run,
    ):
        assert run.wait(timeout=90) == 0, dag_log.read_text()

    with closing(sqlite3.connect(database)) as db:
        states = db.execute(
            "SELECT state, id FROM task_instance WHERE dag_id = 'title_probe'"
        ).fetchall()
    assert len(states) == 1
    state, ti_id = states[0]
    assert state == "success"
    observed = json.loads(output.read_text())
    cmdline = base64.b64decode(observed["cmdline"])
    title = f"airflow worker -- LocalExecutor: {uuid.UUID(ti_id)}".encode()
    assert cmdline[: len(title) + 1] == title + b"\0"
    assert observed["live_env"] == "live-value"
