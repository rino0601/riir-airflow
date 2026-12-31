import os
import subprocess
from pathlib import Path

import pytest

from .probes.support import execution_api, process


@pytest.mark.differential
@pytest.mark.parametrize("activate", [False, True], ids=["airflow", "riir"])
def test_xcom_arg_task_contract(tmp_path, migrated_db_factory, activate):
    dags = tmp_path / "dags"
    dags.mkdir()
    source = Path(__file__).with_name("probes") / "dags" / "xcom_arg_probe.py"
    probe = dags / source.name
    probe.write_bytes(source.read_bytes())
    env = {
        name: value
        for name, value in os.environ.items()
        if not name.startswith("AIRFLOW")
    }
    env.update(
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__DAGS_FOLDER=str(dags),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__CORE__EXECUTOR="LocalExecutor",
        AIRFLOW__CORE__PARALLELISM="1",
        AIRFLOW__API_AUTH__JWT_SECRET="xcom-arg-probe-secret-" * 3,
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{tmp_path / 'airflow.db'}",
        XCOM_ARG_PROBE_NATIVE=str(activate),
    )
    migrated_db_factory.prepare(tmp_path, env)
    log = tmp_path / "dag.log"
    with (
        execution_api(tmp_path, env),
        process([str(probe)], log, env=env, cwd=tmp_path) as run,
    ):
        # One worker executes every mapped slot serially after process startup.
        assert run.wait(timeout=180) == 0, log.read_text()


def test_mapped_output_is_lazy_without_airflow(compat_runtime):
    python, _, env = compat_runtime
    subprocess.run(
        [
            python,
            "-c",
            """
from collections.abc import Sequence
from types import SimpleNamespace
from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.sdk import DAG, BaseOperator

class Batch(BaseOperator):
    is_mapped = True

with DAG("mapped_probe", schedule=None):
    result = Batch(task_id="echo").output
values = result.resolve({"ti": SimpleNamespace(run_id="test")})
assert isinstance(values, Sequence)
assert "unevaluated" in repr(values)
""",
        ],
        env=env,
        check=True,
        timeout=30,
    )
