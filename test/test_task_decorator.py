import os
import subprocess
import sys
from pathlib import Path

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir", "provider-first"])
def test_task_decorator(tmp_path, mode):
    probe = Path(__file__).with_name("probes") / "task_decorator.py"
    subprocess.run(
        [sys.executable, str(probe), mode],
        env={**os.environ, "AIRFLOW_HOME": str(tmp_path)},
        check=True,
        timeout=60,
    )
