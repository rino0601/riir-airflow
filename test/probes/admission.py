"""Run the scheduler through its module entry point and inspect Airflow state."""

import os
import signal
import sys
import time
from contextlib import contextmanager
from pathlib import Path

from support import execution_api, process, query, trigger_run


@contextmanager
def running_scheduler():
    env = os.environ.copy()
    home = Path.cwd()
    log = home / "scheduler.log"
    with (
        execution_api(home, env),
        process(["-m", "riir_airflow.scheduler"], log, env=env, cwd=home) as scheduler,
    ):
        yield scheduler, log


def run_scheduler():
    with running_scheduler() as (scheduler, log):
        assert scheduler.wait(timeout=45) == 0, log.read_text()


def python_module_entry_point():
    trigger_run("older")
    trigger_run("newer")
    run_scheduler()
    assert query("SELECT run_id, state FROM dag_run ORDER BY run_after") == [
        ("older", "running"),
        ("newer", "queued"),
    ]


def scheduled_runs():
    assert query("SELECT run_id FROM dag_run") == []
    run_scheduler()
    assert query(
        "SELECT run_id, logical_date, data_interval_start, data_interval_end, "
        "state, run_type, triggered_by FROM dag_run WHERE dag_id = 'schedule_probe'"
    ) == [
        (
            "scheduled__2026-01-01T00:00:00+00:00",
            "2026-01-01 00:00:00.000000",
            "2026-01-01 00:00:00.000000",
            "2026-01-01 00:00:00.000000",
            "running",
            "scheduled",
            "TIMETABLE",
        )
    ]


def native_task_execution():
    attempts_file = Path("execution-attempts.txt").resolve()
    os.environ["EXECUTION_PROBE_ATTEMPTS"] = str(attempts_file)
    trigger_run("retry_run", dag_id="retry_probe")
    trigger_run("failure_run", dag_id="failure_probe")
    expected = {"failure_run": "failed", "retry_run": "success"}
    with running_scheduler() as (scheduler, log):
        deadline = time.monotonic() + 80
        while scheduler.poll() is None and time.monotonic() < deadline:
            states = dict(query("SELECT run_id, state FROM dag_run"))
            if states == expected:
                scheduler.send_signal(signal.SIGTERM)
                assert scheduler.wait(timeout=10) == 0, log.read_text()
                break
        else:
            raise AssertionError(
                f"Expected terminal DAG states {expected}:\n{log.read_text()}"
            )
    assert sorted(attempts_file.read_text().splitlines()) == [
        "failure:1",
        "failure:2",
        "retry:1",
        "retry:2",
    ]


PROBES = {
    "python_module_entry_point": python_module_entry_point,
    "scheduled_runs": scheduled_runs,
    "native_task_execution": native_task_execution,
}


if __name__ == "__main__":
    PROBES[sys.argv[1]]()
