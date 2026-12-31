import os
import subprocess
import sys
from pathlib import Path


def test_worker_asset_scope(tmp_path, isolated_airflow):
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env.update(
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__WORKERS__STATE_STORE_BACKEND="__main__.Backend",
    )
    isolated_airflow("sdk/_shared/state")
    env["PYTHONPATH"] = str(tmp_path)
    probe = Path(__file__).with_name("probes") / "asset_state.py"
    subprocess.run([sys.executable, probe], env=env, check=True, timeout=60)
