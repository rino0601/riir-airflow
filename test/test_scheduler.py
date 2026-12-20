import os
import shutil
import socket
import sqlite3
import subprocess
import sys
import time
from contextlib import closing
from pathlib import Path

from .probes.support import execution_api, process


def test_scheduler(tmp_path, migrated_db_factory):
    dags = tmp_path / "dags"
    dags.mkdir()
    shutil.copy(Path(__file__).parent / "probes/dags/schedule_probe.py", dags)
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env.update(
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__DAGS_FOLDER=str(dags),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__CORE__DAGS_ARE_PAUSED_AT_CREATION="False",
        AIRFLOW__API_AUTH__JWT_SECRET="schedule-probe-test-secret-" * 3,
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{tmp_path / 'airflow.db'}",
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    subprocess.run(
        [sys.executable, "-m", "airflow", "dag-processor", "--num-runs", "1"],
        env=env,
        cwd=tmp_path,
        check=True,
        timeout=90,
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
                    conn.sendall(b"2")
                deadline = time.monotonic() + 60
                while db.execute("SELECT state FROM dag_run").fetchone() == (
                    "running",
                ):
                    assert scheduler.poll() is None and time.monotonic() < deadline
                assert db.execute("SELECT state FROM dag_run").fetchall() == [
                    ("success",)
                ]
                assert db.execute(
                    "SELECT count(*) FROM task_instance WHERE state='success' AND scheduled_dttm IS NOT NULL AND queued_dttm IS NOT NULL"
                ).fetchone() == (2,)
                assert (tmp_path / "finished").read_text() == "done"
                scheduler.terminate()
                assert scheduler.wait(timeout=15) == 0
                assert db.execute(
                    "SELECT state FROM job WHERE job_type='SchedulerJob' AND end_date IS NOT NULL"
                ).fetchall() == [("success",)]
            except Exception as error:
                error.add_note(log.read_text())
                raise
