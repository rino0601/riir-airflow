import json
import os
import sqlite3
import subprocess
import sys
from contextlib import closing
from importlib.util import find_spec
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


def test_execution_enums(tmp_path):
    probe = Path(__file__).parent / "probes" / "datamodels.py"
    for mode in ("airflow", "riir"):
        home = tmp_path / mode
        home.mkdir()
        subprocess.run(
            [sys.executable, str(probe), mode, str(home / "result.json")],
            env={**os.environ, "AIRFLOW_HOME": str(home)},
            cwd=home,
            check=True,
            timeout=120,
        )
    assert (tmp_path / "airflow/result.json").read_text() == (
        tmp_path / "riir/result.json"
    ).read_text()


@pytest.mark.differential
@pytest.mark.parametrize("mode", ["airflow", "riir"])
def test_bundle_run(tmp_path, migrated_db_factory, mode):
    bundles = []
    for name in ("empty", "selected", "later"):
        root = tmp_path / name
        root.mkdir()
        bundles.append(
            {
                "name": name,
                "classpath": "airflow.dag_processing.bundles.local.LocalDagBundle",
                "kwargs": {"path": str(root)},
            }
        )
    bundles[1]["importers"] = [
        {"classpath": "bundle_importer.BundleImporter", "extensions": ["sample"]}
    ]
    (tmp_path / "selected/extra.sample").touch()
    (tmp_path / "bundle_importer.py").write_bytes(
        (Path(__file__).parent / "probes/bundle_importer.py").read_bytes()
    )
    probe = tmp_path / "selected/nested/manual.py"
    probe.parent.mkdir()
    probe.write_bytes(
        (Path(__file__).parent / "probes/dags/bundle_test_probe.py").read_bytes()
    )
    (tmp_path / "selected/broken.py").write_text(
        'from airflow.sdk import DAG\nraise ValueError("bundle failure")\n'
    )
    (tmp_path / "later/manual.py").write_text(
        "from airflow.sdk import DAG\nfrom pathlib import Path\n"
        'Path("later-loaded").touch()\ndag = DAG("bundle_target", schedule=None)\n'
    )
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env.update(
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_CONFIG_LIST=json.dumps(bundles),
        AIRFLOW__SDK__COORDINATORS=json.dumps(
            {"node": {"classpath": "airflow.sdk.coordinators.node.NodeCoordinator"}}
        ),
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{tmp_path / 'airflow.db'}",
        DAG_TEST_NATIVE=str(mode == "riir"),
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    if mode == "riir":
        # Airflow ORM setup and standard providers still import DagBag.
        # Expose that real class alone in the isolated installation.
        package = Path(find_spec("airflow").origin).parent
        isolated = tmp_path / "airflow"
        (isolated / "dag_processing").mkdir(parents=True)
        for entry in package.iterdir():
            if entry.name not in {"dag_processing", "__pycache__"}:
                (isolated / entry.name).symlink_to(entry)
        for entry in (package / "dag_processing").iterdir():
            if entry.name not in {"dagbag.py", "__pycache__"}:
                (isolated / "dag_processing" / entry.name).symlink_to(entry)
        processing = isolated / "dag_processing"
        (processing / "installed.py").symlink_to(package / "dag_processing/dagbag.py")
        (processing / "dagbag.py").write_text("from .installed import DagBag\n")
    env["PYTHONPATH"] = os.pathsep.join((str(tmp_path), env.get("PYTHONPATH", "")))
    subprocess.run(
        [sys.executable, str(probe)], env=env, cwd=tmp_path, check=True, timeout=90
    )
    assert not (tmp_path / "later-loaded").exists()
    with closing(sqlite3.connect(database)) as db:
        assert db.execute(
            "SELECT dag_id, bundle_name, relative_fileloc FROM dag ORDER BY dag_id"
        ).fetchall() == [
            ("bundle_sibling", "selected", "nested/manual.py"),
            ("bundle_target", "selected", "nested/manual.py"),
            ("selected_extra", "selected", "extra.sample"),
        ]
        assert db.execute(
            "SELECT bundle_name, source_reference FROM import_error WHERE stacktrace LIKE '%bundle failure%'"
        ).fetchall() == [("selected", "broken.py")]
        assert db.execute(
            "SELECT source_reference FROM import_error WHERE stacktrace LIKE '%routing failure%'"
        ).fetchall() == [("unowned.mjs",)]
        assert db.execute(
            "SELECT fileloc, source_code FROM dag_code ORDER BY fileloc DESC"
        ).fetchall() == [(str(probe), probe.read_text())] * 2 + [
            (str(tmp_path / "selected/extra.sample"), "source of selected_extra")
        ]
