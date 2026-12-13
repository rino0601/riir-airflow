import json
import os
import sqlite3
from contextlib import closing
from pathlib import Path

import pytest

from .probes.support import execution_api, process


@pytest.mark.differential
@pytest.mark.parametrize("activate", [False, True], ids=["airflow", "riir"])
def test_skipmixin_task_contract(tmp_path, migrated_db_factory, activate):
    dags = tmp_path / "dags"
    dags.mkdir()
    source = Path(__file__).with_name("probes") / "dags" / "skipmixin_probe.py"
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
        AIRFLOW__CORE__PARALLELISM="2",
        AIRFLOW__API_AUTH__JWT_SECRET="skipmixin-probe-secret-" * 3,
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{tmp_path / 'airflow.db'}",
        SKIPMIXIN_PROBE_NATIVE=str(activate),
    )
    migrated_db_factory.prepare(tmp_path, env)
    log = tmp_path / "dag.log"
    with (
        execution_api(tmp_path, env),
        process([str(probe)], log, env=env, cwd=tmp_path) as run,
    ):
        assert run.wait(timeout=90) == 0, log.read_text()

    with closing(sqlite3.connect(tmp_path / "airflow.db")) as database:
        assert database.execute(
            "SELECT state FROM dag_run WHERE dag_id = 'skipmixin_probe'"
        ).fetchall() == [("success",)]
        states = database.execute(
            "SELECT task_id, region_index, state FROM task_instance "
            "WHERE dag_id = 'skipmixin_probe' AND working_set IS TRUE"
        ).fetchall()
        decisions = {
            (task_id, index): json.loads(value)
            for task_id, index, value in database.execute(
                "SELECT ti.task_id, ti.region_index, xcom.value FROM xcom_v2 xcom "
                "JOIN task_instance ti ON ti.id = xcom.task_instance_id "
                "WHERE ti.dag_id = 'skipmixin_probe' AND ti.working_set IS TRUE "
                "AND xcom.key = 'skipmixin_key'"
            )
        }

    assert set(states) == {
        ("mixed", -1, "success"),
        ("multiple.one", -1, "success"),
        ("multiple.two", -1, "success"),
        ("standalone", -1, "success"),
        ("none", -1, "success"),
        ("unselected", -1, "skipped"),
        ("branch", -1, "success"),
        ("selected.root", -1, "success"),
        ("selected.leaf", -1, "success"),
        ("join", -1, "success"),
        ("rejected", -1, "skipped"),
        ("gate", -1, "success"),
        ("blocked", -1, "skipped"),
        ("mapped.gate", 0, "success"),
        ("mapped.gate", 1, "success"),
        ("mapped.target", 0, "skipped"),
        ("mapped.target", 1, "success"),
        ("invalid_branch", -1, "success"),
    }
    assert set(decisions.pop(("branch", -1))["followed"]) == {"selected.root", "join"}
    assert set(decisions.pop(("mixed", -1))["followed"]) == {
        "multiple.one",
        "multiple.two",
        "standalone",
    }
    assert decisions == {
        ("none", -1): {"followed": []},
        ("gate", -1): {"skipped": ["blocked"]},
        ("mapped.gate", 0): {"skipped": ["mapped.target"]},
    }
