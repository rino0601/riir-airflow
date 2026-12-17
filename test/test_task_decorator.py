import os
import subprocess
import sys
from importlib.metadata import distribution
from pathlib import Path

import pytest


def without_setup_teardown(root):
    # Shadow only the package ancestors. Keep all other SDK files available.
    source = distribution("apache-airflow-task-sdk").locate_file("airflow")
    target = root / "airflow"
    for excluded in ("sdk", "definitions", "decorators", "setup_teardown.py"):
        target.mkdir()
        for child in source.iterdir():
            if child.name not in (excluded, "__pycache__"):
                (target / child.name).symlink_to(child)
        source = source / excluded
        target = target / excluded


@pytest.mark.parametrize("mode", ["airflow", "riir", "provider-first"])
def test_task_decorator(tmp_path, mode):
    probe = Path(__file__).with_name("probes") / "task_decorator.py"
    env = {**os.environ, "AIRFLOW_HOME": str(tmp_path)}
    if mode == "riir":
        without_setup_teardown(tmp_path)
        env["PYTHONPATH"] = str(tmp_path)
    subprocess.run(
        [sys.executable, str(probe), mode],
        env=env,
        check=True,
        timeout=60,
    )
