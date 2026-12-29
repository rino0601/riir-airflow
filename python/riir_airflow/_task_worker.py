"""Entry point for one SQLite-backed local DAG.test attempt."""

import sys

from riir_airflow import _bootstrap, _lowlevel

if __name__ == "__main__":
    _bootstrap.activate()
    database, run, attempt = sys.argv[1:]
    _lowlevel._execute_local_task(database, int(run), attempt)
