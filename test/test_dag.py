import json
import os
import sqlite3
import subprocess
import sys
import zipfile
from contextlib import closing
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
@pytest.mark.parametrize(
    "filename",
    ["dag_test_probe.py", "asset_decorator_probe.py", "bundle_test_probe.py"],
)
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
        AIRFLOW__CORE__PARALLELISM="1",
        AIRFLOW__CORE__EXECUTOR="LocalExecutor",
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{tmp_path / 'airflow.db'}",
        DAG_TEST_NATIVE=str(mode == "riir"),
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    subprocess.run(
        [sys.executable, str(probe)], env=env, cwd=tmp_path, check=True, timeout=90
    )
    if filename == "asset_decorator_probe.py":
        with closing(sqlite3.connect(database)) as db:
            assert (
                db.execute("""SELECT r.dag_id,r.task_id,a.name FROM task_outlet_asset_reference r
                JOIN asset a ON a.id=r.asset_id JOIN asset_active USING(name,uri) ORDER BY r.dag_id,a.name""").fetchall()
                == [
                    ("produce", "generate", "report"),
                    ("publish", "publish", "archive"),
                    ("publish", "publish", "summary"),
                    ("stacked", "stacked", "stacked"),
                ]
            )
            (data,) = db.execute(
                "SELECT data FROM serialized_dag WHERE dag_id='publish'"
            ).fetchone()
            definition = json.loads(data)["dag"]
            assert definition["tasks"][0]["__var"]["inlets"] == [
                {"__type": "asset_ref", "__var": {"name": "report"}}
            ]
            assert sorted(edge["label"] for edge in definition["dag_dependencies"]) == [
                "archive",
                "summary",
            ]
    if filename == "dag_test_probe.py":
        with closing(sqlite3.connect(database)) as db:
            assert db.execute("""SELECT data->>'$.dag.default_args.__var.owner',
                data->>'$.dag.default_args.__var.retries' FROM serialized_dag
                WHERE dag_id='mapped_defaults'""").fetchone() == ("team", 2)
            assert db.execute(
                """SELECT try_number,state,working_set,archived_reason
                   FROM task_instance WHERE dag_id='manual_options' AND task_id='retry_once'
                   ORDER BY try_number"""
            ).fetchall() == [
                (1, "up_for_retry", None, "retry"),
                (2, "success", 1, None),
            ]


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


@pytest.mark.parametrize(
    "mode,node",
    [
        ("airflow", False),
        ("compat", False),
        pytest.param("airflow", True, marks=pytest.mark.differential),
        pytest.param("riir", True, marks=pytest.mark.differential),
    ],
)
@pytest.mark.parametrize("team", [None, "blue"])
def test_bundle_run(tmp_path, migrated_db_factory, mode, compat_runtime, team, node):
    python, _, env = compat_runtime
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
    (tmp_path / "selected/extra.sample").write_text("warn")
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
    env = env.copy()
    env.update(
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_CONFIG_LIST=json.dumps(bundles),
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{tmp_path / 'airflow.db'}",
        DAG_TEST_NATIVE=str(mode != "airflow"),
    )
    if node:
        env["AIRFLOW__SDK__COORDINATORS"] = json.dumps(
            {"node": {"classpath": "airflow.sdk.coordinators.node.NodeCoordinator"}}
        )
    database = migrated_db_factory.prepare(tmp_path, env)
    if team:
        bundles[1]["team_name"] = team
        env["AIRFLOW__CORE__MULTI_TEAM"] = "True"
        env["AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_CONFIG_LIST"] = json.dumps(bundles)
        with closing(sqlite3.connect(database)) as db:
            db.execute("INSERT INTO team(name) VALUES (?)", (team,))
            db.commit()
    env["PYTHONPATH"] = os.pathsep.join((str(tmp_path), env.get("PYTHONPATH", "")))
    subprocess.run(
        [python if mode == "compat" else sys.executable, str(probe)],
        env=env,
        cwd=tmp_path,
        check=True,
        timeout=90,
    )
    assert not (tmp_path / "later-loaded").exists()
    with closing(sqlite3.connect(database)) as db:
        assert db.execute(
            "SELECT dag_bundle_name, team_name FROM dag_bundle_team"
        ).fetchall() == ([("selected", team)] if team else [])
        assert db.execute(
            "SELECT dag_id, warning_type, message FROM dag_warning"
        ).fetchall() == [("selected_extra", "sample:field", "check field")]
        assert db.execute(
            "SELECT language FROM dag_code WHERE dag_id='selected_extra'"
        ).fetchone() == ("text",)
        (data,) = db.execute(
            "SELECT data FROM serialized_dag WHERE dag_id = 'bundle_target'"
        ).fetchone()
        pool = json.loads(data)["dag"]["tasks"][0]["__var"].get("pool", "default_pool")
        assert pool == ("default_pool_blue" if team else "default_pool")
        assert db.execute("SELECT pool FROM task_instance").fetchall() == [
            ("default_pool",)
        ]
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
            "SELECT source_reference FROM import_error WHERE stacktrace LIKE '%routing failure%' ORDER BY source_reference"
        ).fetchall() == (
            [("unowned.mjs",)] if node else [("owned.min.mjs",), ("unowned.mjs",)]
        )
        assert db.execute(
            "SELECT fileloc, source_code FROM dag_code ORDER BY fileloc DESC"
        ).fetchall() == [(str(probe), probe.read_text())] * 2 + [
            (str(tmp_path / "selected/extra.sample"), "source of selected_extra")
        ]

        (tmp_path / "selected/extra.sample").write_text("")
        subprocess.run(
            [python if mode == "compat" else sys.executable, str(probe)],
            env=env,
            cwd=tmp_path,
            check=True,
            timeout=90,
        )
        assert db.execute("SELECT dag_id FROM dag_warning").fetchall() == []


@pytest.mark.parametrize("mode", ["airflow", "riir"])
@pytest.mark.parametrize("zone, hour", [("UTC", 12), ("Asia/Seoul", 3)])
def test_dag_timezone(tmp_path, mode, zone, hour):
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env.update(AIRFLOW_HOME=str(tmp_path), AIRFLOW__CORE__DEFAULT_TIMEZONE=zone)
    subprocess.run(
        [
            sys.executable,
            "-c",
            """
import sys
from datetime import datetime, UTC
from zoneinfo import ZoneInfo

if sys.argv[1] == "riir":
    from riir_airflow import _bootstrap
    _bootstrap.activate()
from airflow.sdk import DAG

assert str(DAG("minimal").timezone) == sys.argv[2]
expected = datetime(2026, 1, 1, int(sys.argv[3]), tzinfo=UTC)
for start in (datetime(2026, 1, 1, 12), "2026-01-01T12:00:00"):
    dag = DAG("defaults", default_args={"start_date": start})
    assert str(dag.timezone) == sys.argv[2]
    assert dag.start_date == dag.default_args["start_date"] == expected

dag = DAG("explicit", start_date=datetime(2026, 1, 1, 12, tzinfo=ZoneInfo("America/New_York")),
          default_args={"end_date": "2026-01-02T12:00:00"})
assert str(dag.timezone) == "America/New_York"
assert dag.start_date.isoformat() == "2026-01-01T17:00:00+00:00"
assert dag.default_args["end_date"].isoformat() == "2026-01-02T17:00:00+00:00"
""",
            mode,
            zone,
            str(hour),
        ],
        env=env,
        check=True,
        timeout=90,
    )


def test_dag_auto_registration(tmp_path):
    subprocess.run(
        [
            sys.executable,
            "-c",
            r"""
from pathlib import Path
from types import SimpleNamespace
import sys

from riir_airflow import _bootstrap
_bootstrap.activate()
from airflow.sdk import DAG, importers

root = Path(sys.argv[1])
source = root / "unnamed.py"
source.write_text('''
from airflow.sdk import DAG, TaskGroup
from airflow.providers.standard.operators.empty import EmptyOperator

with DAG("unnamed", schedule=None):
    with DAG("ignored", schedule=None, auto_register=False):
        EmptyOperator(task_id="ignored_task")
    with TaskGroup("outer"):
        with TaskGroup("inner"):
            EmptyOperator(task_id="nested")
        EmptyOperator(task_id="sibling")
    EmptyOperator(task_id="root")
''')
result = importers.PythonDagImporter().import_definition(
    importers.FilesystemDagDefinition(source), SimpleNamespace(path=root, name="test")
)
assert result.success, result.errors
dag, = result.dags
assert type(dag) is DAG and dag.dag_id == "unnamed"
assert set(dag.task_ids) == {"outer.inner.nested", "outer.sibling", "root"}
""",
            str(tmp_path),
        ],
        env={**os.environ, "AIRFLOW_HOME": str(tmp_path)},
        check=True,
        timeout=90,
    )


def test_named_bundle_importers(tmp_path, compat_runtime):
    python, _, env = compat_runtime
    subprocess.run(
        [
            str(python),
            "-I",
            "-c",
            """
from riir_airflow import _bootstrap
_bootstrap.activate()
from airflow.sdk import importers

get = importers.get_importer_registry
named = get("example")
assert isinstance(named.get_importer("dag.py"), importers.PythonDagImporter)
assert isinstance(named.get_importer("dag.zip"), importers.ZipImporter)
assert named.can_handle("dag.custom")
assert not get("other").can_handle("dag.custom")
importers.reset_importer_registry()
assert get("example") is not named
""",
        ],
        cwd=tmp_path,
        env={
            **env,
            "AIRFLOW_HOME": str(tmp_path),
            "AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_CONFIG_LIST": json.dumps(
                [
                    {
                        "name": "example",
                        "importers": [
                            {"classpath": "example.Loader", "extensions": ["custom"]}
                        ],
                    }
                ]
            ),
        },
        check=True,
        timeout=30,
    )


@pytest.mark.parametrize("mode", ["airflow", "riir"])
def test_external_coordinator(tmp_path, mode):
    (tmp_path / "external.py").write_text(
        """from pathlib import Path
from airflow.sdk.coordinators.node import NodeCoordinator

class External(NodeCoordinator):
    def __init__(self):
        Path("constructed").touch()
        raise AssertionError

Path("loaded").touch()
"""
    )
    root = tmp_path / "example"
    root.mkdir()
    (root / "dag.py").write_text(
        'from airflow.sdk import DAG\ndag = DAG("external_example", schedule=None)\n'
    )
    (root / "packed.min.mjs").write_text("//# airflowBundle=example")
    (root / "plain.min.mjs").touch()
    (root / "binary").write_bytes(b"AFBNDL01")
    (root / "plain").touch()
    with zipfile.ZipFile(root / "plain.jar", "w"):
        pass
    with zipfile.ZipFile(root / "app.jar", "w") as jar:
        jar.writestr(
            "META-INF/MANIFEST.MF",
            "Main-Class: App\nAirflow-Java-SDK-Sources: index.json\n",
        )
        jar.writestr(
            "index.json", json.dumps({"dag_source_paths": {"demo": "App.java"}})
        )
        jar.writestr("META-INF/airflow/sources/App.java", "class App {}")
    subprocess.run(
        [
            sys.executable,
            "-c",
            """
import sys
from pathlib import Path
from types import SimpleNamespace
import os
import pytest
if sys.argv[1] == "riir":
    from riir_airflow import _bootstrap
    _bootstrap.activate()
from airflow.sdk import importers
named = importers.get_importer_registry("example")
assert Path("loaded").exists()
assert not Path("constructed").exists()
node = named.get_importer(Path("packed.min.mjs"))
assert node.can_handle("packed.min.mjs")
assert not node.can_handle("plain.mjs")
bundle = SimpleNamespace(name="example", path=Path.cwd() / "example")
ids, artifacts = [], []
for importer, item in named.list_dag_definitions(bundle):
    result = importer.import_definition(item, bundle)
    if item.path.name != "dag.py":
        assert importer is named.get_importer(item.path)
        assert result.errors
        if item.path.name == "app.jar":
            source = importer.get_source_code(item, dag_id="demo")
            assert source.language == "java" and source.source_code == "class App {}"
        else:
            with pytest.raises(ValueError):
                importer.get_source_code(item)
        artifacts.append(item.path.name)
    ids.extend(dag.dag_id for dag in result.dags)
assert ids == ["external_example"], ids
assert sorted(artifacts) == ["app.jar", "binary", "packed.min.mjs"], artifacts
os.environ["AIRFLOW__SDK__QUEUE_TO_COORDINATOR"] = '{"default":"missing"}'
assert importers.get_importer_registry("example") is named
importers.reset_importer_registry()
invalid = importers.get_importer_registry("example")
assert invalid.can_handle("dag.py")
assert not invalid.can_handle("app.jar")
del os.environ["AIRFLOW__SDK__QUEUE_TO_COORDINATOR"]
importers.reset_importer_registry()
assert importers.get_importer_registry("example").can_handle("app.jar")
assert not Path("constructed").exists()
""",
            mode,
        ],
        cwd=tmp_path,
        env={
            **{k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")},
            "AIRFLOW_HOME": str(tmp_path),
            "AIRFLOW__SDK__COORDINATORS": json.dumps(
                {
                    "node": {"classpath": "external.External"},
                    "java": {
                        "classpath": "airflow.sdk.coordinators.java.JavaCoordinator"
                    },
                    "exe": {
                        "classpath": "airflow.sdk.coordinators.executable.ExecutableCoordinator"
                    },
                }
            ),
        },
        check=True,
        timeout=60,
    )


def test_custom_timetable_dates(compat_runtime):
    python, _, env = compat_runtime
    subprocess.run(
        [
            python,
            "-c",
            """
from datetime import UTC, datetime, timedelta
from types import SimpleNamespace

import pendulum
from riir_airflow._bootstrap import activate

activate()
from airflow.sdk import DAG
from airflow.timetables.base import Timetable

class Schedule(Timetable):
    pass

schedule = Schedule()
dag = DAG("custom_schedule", schedule=schedule)
assert dag.timetable is schedule
assert not schedule.asset_condition and not schedule.asset_condition.requires_batching
event = SimpleNamespace(timestamp=datetime(2026, 11, 1, 1, 30))
triggered = datetime(2026, 11, 1, 7, tzinfo=UTC)
[(when, events)] = schedule.group_asset_events([event], triggered)
assert events == [event] and isinstance(when, pendulum.DateTime)
assert when.utcoffset() == timedelta(hours=-5)
assert when.in_timezone("UTC") == triggered - timedelta(minutes=30)
assert schedule.localize_partition_datetime(triggered).utcoffset() == timedelta(0)
""",
        ],
        env={**env, "AIRFLOW__CORE__DEFAULT_TIMEZONE": "America/New_York"},
        check=True,
        timeout=30,
    )


@pytest.mark.parametrize(
    "fail_cleanup,fail_run,state",
    [(False, True, "success"), (True, False, "success"), (True, True, "failed")],
)
def test_lifecycle_worker(
    tmp_path, compat_runtime, migrated_db_factory, fail_cleanup, fail_run, state
):
    python, _, env = compat_runtime
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__EXECUTOR="LocalExecutor",
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
    )
    database = migrated_db_factory.prepare(tmp_path, env)
    dags = tmp_path / "dags"
    dags.mkdir()
    probe = tmp_path / "lifecycle.py"
    probe.write_text(f"""
from riir_airflow import _bootstrap
_bootstrap.activate()
from airflow.sdk import DAG, setup, teardown

with DAG("lifecycle", schedule=None) as dag:
    @setup
    def prepare():
        return 42

    @teardown(on_failure_fail_dagrun={fail_run})
    def cleanup(value):
        if {fail_cleanup}:
            raise RuntimeError("cleanup failed")
        return value + 1

    cleanup(prepare())

if __name__ == "__main__":
    assert dag.test(use_executor=True).state == "{state}"
""")
    (dags / probe.name).write_bytes(probe.read_bytes())
    with subprocess.Popen([python, probe], cwd=tmp_path, env=env) as parent:
        assert parent.wait(timeout=60) == 0
    with closing(sqlite3.connect(database)) as db:
        cleanup, prepare = db.execute("""
            SELECT t.task_id, t.state, r.state, x.value, t.pid
            FROM task_instance t JOIN dag_run r USING(dag_id, run_id)
            LEFT JOIN xcom_v2 x ON x.task_instance_id=t.id AND x.key='return_value'
            ORDER BY t.task_id
        """).fetchall()
        assert prepare[:4] == ("prepare", "success", state, 42)
        assert cleanup[:4] == (
            "cleanup",
            "failed" if fail_cleanup else "success",
            state,
            None if fail_cleanup else 43,
        )
        assert all(row[4] and row[4] != parent.pid for row in (prepare, cleanup))


@pytest.mark.parametrize("stock", [True, False], ids=["airflow", "compat"])
def test_duplicate_dag_across_bundles(
    tmp_path, migrated_db_factory, compat_runtime, stock
):
    python, _, env = compat_runtime
    database = migrated_db_factory.prepare(tmp_path, env)
    bundles = []
    for name in ("west", "east"):
        root = tmp_path / name
        root.mkdir()
        bundles.append(
            dict(
                name=name,
                classpath="airflow.dag_processing.bundles.local.LocalDagBundle",
                kwargs={"path": str(root)},
            )
        )
    env = dict(
        env,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__LOAD_EXAMPLES="False",
        AIRFLOW__DAG_PROCESSOR__PARSING_PROCESSES="1",
        AIRFLOW__DAG_PROCESSOR__DAG_BUNDLE_CONFIG_LIST=json.dumps(bundles),
        AIRFLOW__CORE__MIN_SERIALIZED_DAG_UPDATE_INTERVAL="0",
    )
    command = (
        [sys.executable, "-m", "airflow", "dag-processor", "--num-runs", "1"]
        if stock
        else [python, "-m", "riir_airflow", "dag-processor"]
    )
    with closing(sqlite3.connect(database)) as db:
        for step, owner in enumerate(("west", "east", "east")):
            for name in ("west", "east"):
                source = f'from airflow.sdk import DAG\nunique = DAG("{name}", schedule=None)\n'
                if step == 0 or name == "east":
                    source += (
                        f'shared = DAG("shared", schedule=None, description="{name}")\n'
                    )
                (tmp_path / name / "probe.py").write_text(source)
            subprocess.run(command, env=env, cwd=tmp_path, check=True, timeout=90)
            assert (
                db.execute("""SELECT d.dag_id,d.bundle_name,v.bundle_name,v.version_number,
                    d.fileloc,d.relative_fileloc,d.description
                FROM dag d JOIN dag_version v USING(dag_id)
                JOIN serialized_dag s ON s.dag_version_id=v.id
                JOIN dag_code c ON c.dag_version_id=v.id
                WHERE c.fileloc=d.fileloc AND NOT d.is_stale AND NOT d.has_import_errors ORDER BY d.dag_id""").fetchall()
                == [
                    (
                        dag,
                        bundle,
                        bundle,
                        1,
                        str(tmp_path / bundle / "probe.py"),
                        "probe.py",
                        description,
                    )
                    for dag, bundle, description in [
                        ("east", "east", None),
                        ("shared", owner, owner),
                        ("west", "west", None),
                    ]
                ]
            )
            assert db.execute("SELECT 1 FROM import_error").fetchall() == []
            assert db.execute(
                "SELECT dag_id,warning_type FROM dag_warning"
            ).fetchall() == ([("shared", "duplicate dag id")] if step < 2 else [])
