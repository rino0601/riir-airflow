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
            if child.name == "_internal" and source.name == "definitions":
                internal = target / child.name
                internal.mkdir()
                for module in child.iterdir():
                    if module.name not in ("setup_teardown.py", "__pycache__"):
                        (internal / module.name).symlink_to(module)
            elif child.name not in (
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


@pytest.mark.parametrize("mode", ["airflow", "riir", "provider-first"])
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
    if mode == "provider-first":
        return
    for message in (
        "Task was skipped due to condition.",
        "configured reason",
        "dynamic reason",
    ):
        assert message in result.stdout, result.stdout
    with closing(sqlite3.connect(tmp_path / "airflow.db")) as db:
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
