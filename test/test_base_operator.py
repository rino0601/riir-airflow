import os
import subprocess
import sys
from importlib.metadata import distribution
from pathlib import Path

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir", "without-timezone"])
def test_base_operator(tmp_path, mode):
    probe = Path(__file__).with_name("probes") / "base_operator.py"
    env = {
        **os.environ,
        "AIRFLOW_HOME": str(tmp_path),
        "AIRFLOW__CORE__DEFAULT_TIMEZONE": "Asia/Seoul",
        "AIRFLOW__SCHEDULER__IGNORE_FIRST_DEPENDS_ON_PAST_BY_DEFAULT": "True",
    }
    if mode in ("riir", "without-timezone"):
        # Remove one installed SDK module at a time.
        source = distribution("apache-airflow-task-sdk").locate_file("airflow")
        target = tmp_path / "airflow"
        path = (
            ("sdk", "bases", "operator.py")
            if mode == "riir"
            else ("sdk", "timezone.py")
        )
        for excluded in path:
            target.mkdir()
            for child in source.iterdir():
                if child.name not in (excluded, "__pycache__"):
                    (target / child.name).symlink_to(child)
            source = source / excluded
            target = target / excluded
        env["PYTHONPATH"] = str(tmp_path)
    subprocess.run(
        [sys.executable, str(probe), mode],
        env=env,
        check=True,
        timeout=60,
    )
