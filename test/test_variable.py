import os
from pathlib import Path

import pytest

from .probes.support import execution_api, process


@pytest.mark.differential
@pytest.mark.parametrize("activate", [False, True], ids=["airflow", "riir"])
def test_variable_task_contract(tmp_path, migrated_db_factory, activate):
    dags = tmp_path / "dags"
    dags.mkdir()
    probes = Path(__file__).with_name("probes")
    source = probes / "dags" / "variable_probe.py"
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
        AIRFLOW__API_AUTH__JWT_SECRET="variable-probe-secret-" * 3,
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{tmp_path / 'airflow.db'}",
        AIRFLOW__WORKERS__SECRETS_BACKEND="variable_secrets.VariableProbeBackend",
        AIRFLOW_CONN_CONNECTION_PROBE_DENIED="fs://must-remain-hidden",
        AIRFLOW_CONN_CONNECTION_PROBE_FALLBACK='{"conn_type": "fs", "extra": {"path": "/tmp"}}',
        AIRFLOW_VAR_VARIABLE_PROBE_DENIED="must remain hidden",
        AIRFLOW_VAR_VARIABLE_PROBE_FALLBACK="fallback backend",
        PYTHONPATH=os.pathsep.join(
            filter(None, (str(probes), os.environ.get("PYTHONPATH")))
        ),
        AIRFLOW_VAR_VARIABLE_PROBE_ENV='{"source": "environment"}',
        VARIABLE_PROBE_NATIVE=str(activate),
    )
    migrated_db_factory.prepare(tmp_path, env)
    setup_log = tmp_path / "connection.log"
    with process(
        [
            "-m",
            "airflow",
            "connections",
            "add",
            "connection_probe_db",
            "--conn-uri",
            "postgres://reader:probe-secret@database:5432/example?sslmode=require",
        ],
        setup_log,
        env=env,
        cwd=tmp_path,
    ) as setup:
        assert setup.wait(timeout=30) == 0, setup_log.read_text()
    log = tmp_path / "dag.log"
    with (
        execution_api(tmp_path, env),
        process([str(probe)], log, env=env, cwd=tmp_path) as run,
    ):
        assert run.wait(timeout=90) == 0, log.read_text()
