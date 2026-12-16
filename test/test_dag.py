import os
import subprocess
import sys
from pathlib import Path

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir"])
@pytest.mark.parametrize("probe", ["dag.py", "importers.py"])
def test_dag_contract(tmp_path, mode, probe):
    subprocess.run(
        [sys.executable, str(Path(__file__).parent / "probes" / probe), mode],
        env={**os.environ, "AIRFLOW_HOME": str(tmp_path)},
        check=True,
        timeout=90,
    )


@pytest.mark.differential
@pytest.mark.parametrize("mode", ["airflow", "riir"])
@pytest.mark.parametrize("filename", ["dag_test_probe.py", "asset_decorator_probe.py"])
def test_manual_run_options(tmp_path, migrated_db_factory, mode, filename):
    dags = tmp_path / "dags"
    dags.mkdir()
    source = Path(__file__).parent / "probes" / "dags" / filename
    probe = dags / source.name
    probe.write_bytes(source.read_bytes())
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env.update(
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__DAGS_FOLDER=str(dags),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{tmp_path / 'airflow.db'}",
        DAG_TEST_NATIVE=str(mode == "riir"),
    )
    migrated_db_factory.prepare(tmp_path, env)
    subprocess.run(
        [sys.executable, str(probe)], env=env, cwd=tmp_path, check=True, timeout=90
    )
