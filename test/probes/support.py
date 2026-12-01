import os
import signal
import socket
import sqlite3
import subprocess
import sys
import time
from contextlib import closing, contextmanager

import httpx


def trigger_run(run_id, *, dag_id="admission_probe"):
    run_command(
        [sys.executable, "-m", "airflow", "dags", "trigger", "--run-id", run_id, dag_id]
    )


def query(sql):
    with closing(sqlite3.connect("airflow.db")) as connection:
        return connection.execute(sql).fetchall()


def run_command(command):
    result = subprocess.run(
        command,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert result.returncode == 0, result.stdout + result.stderr


_EXECUTION_API = """\
import sys

import uvicorn
from airflow.api_fastapi.app import create_app

uvicorn.run(create_app(apps="execution"), fd=int(sys.argv[1]))
"""


@contextmanager
def process(args, log, *, env, cwd, pass_fds=()):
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
    raise AssertionError(f"Execution API did not start:\n{log.read_text()}")


@contextmanager
def execution_api(home, env):
    api_log = home / "execution-api.log"
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
        env["AIRFLOW__CORE__EXECUTION_API_SERVER_URL"] = (
            f"http://127.0.0.1:{port}/execution/"
        )
        with process(
            ["-c", _EXECUTION_API, str(listener.fileno())],
            api_log,
            env=env,
            cwd=home,
            pass_fds=(listener.fileno(),),
        ) as api:
            _wait_for_api(api, port, api_log)
            try:
                yield
            except (AssertionError, subprocess.TimeoutExpired) as error:
                error.add_note(api_log.read_text())
                raise
