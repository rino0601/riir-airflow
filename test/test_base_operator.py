import os
import subprocess
import sys
from importlib.metadata import distribution
from pathlib import Path

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir", "provider-first"])
def test_base_operator(tmp_path, mode):
    probe = Path(__file__).with_name("probes") / "base_operator.py"
    env = {
        **os.environ,
        "AIRFLOW_HOME": str(tmp_path),
        "AIRFLOW__CORE__DEFAULT_TIMEZONE": "Asia/Seoul",
    }
    if mode == "riir":
        # Exercise the public SDK without the installed operator implementation.
        source = distribution("apache-airflow-task-sdk").locate_file("airflow")
        target = tmp_path / "airflow"
        for excluded in ("sdk", "bases", "operator.py"):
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
