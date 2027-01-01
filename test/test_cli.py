import json
import os
import subprocess
import sys
from decimal import Decimal
from pathlib import Path
from zipfile import ZipFile

import pytest
from riir_airflow.__main__ import cli_app

INVALID_MODE = "Invalid parameter. Use 'prod' or 'dev'."


def test_cli_mode_show(monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "--mode", "prod", "show"])
    cli_app()
    assert capsys.readouterr().out == "show \"settings.mode='prod'\"\n"


@pytest.mark.parametrize("mode", ["", "-1", "-.5", "can't", "both'\"", "한글\n\t\\"])
def test_cli_show_preserves_mode_repr(monkeypatch, capsys, mode):
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "--mode", mode, "show"])
    cli_app()
    assert capsys.readouterr().out == f'show "settings.mode={mode!r}"\n'


def test_cli_default_mode_show(standalone_runtime, tmp_path):
    _, cli, env = standalone_runtime
    result = subprocess.run(
        [str(cli), "show"],
        cwd=tmp_path,
        env=env,
        check=True,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert result.stdout == "show \"settings.mode='dev'\"\n"
    assert result.stderr == ""


def test_dags_install_guidance(standalone_runtime, tmp_path):
    _, cli, env = standalone_runtime
    result = subprocess.run(
        [str(cli), "dags", "list"],
        cwd=tmp_path,
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert result.returncode == 1
    assert "uv add 'riir-airflow[compat,api-server]'" in result.stderr
    assert "Traceback" not in result.stderr


def test_cli_env_mode_show(monkeypatch, capsys):
    monkeypatch.setenv("RIIR_MODE", "prod")
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "show"])
    cli_app()
    assert capsys.readouterr().out == "show \"settings.mode='prod'\"\n"


@pytest.mark.parametrize(
    ("args", "settings", "code", "message"),
    [
        ([], None, 1, "CLI subcommand is required"),
        (["bogus"], None, 2, "unrecognized subcommand"),
        (["show", "--mode", "dev"], None, 2, "--mode"),
        (["serve", "--port"], None, 2, "--port"),
        (["serve", "--native"], None, 2, "--native"),
        (["serve", "--no-native"], None, 2, "--no-native"),
        (["--mode=null", "show"], None, 1, "mode: Input should be a valid string"),
        (["serve", "--port", "-1"], None, 1, "greater than or equal to 0"),
        (["serve", "--port", "-.5"], None, 1, "valid integer"),
        (
            ["serve", "--port=bad"],
            None,
            1,
            "serve.port: Input should be a valid integer",
        ),
        (
            ["serve"],
            '{"port": 65536}',
            1,
            "less than or equal to 65535",
        ),
    ],
)
def test_cli_errors(monkeypatch, capsys, args, settings, code, message):
    if settings is not None:
        monkeypatch.setenv("RIIR_SERVE", settings)
    monkeypatch.setattr(sys, "argv", ["riir-airflow", *args])
    with pytest.raises(SystemExit) as exc:
        cli_app()
    assert exc.value.code == code
    output = capsys.readouterr()
    assert not output.out
    assert message in output.err


@pytest.mark.parametrize(
    ("args", "features"),
    [
        (["--help"], ["--mode", "serve", "show"]),
        (["serve", "--help"], ["--port"]),
        (["show", "--help"], ["show", "--help"]),
    ],
)
def test_cli_help(standalone_runtime, tmp_path, args, features):
    _, cli, env = standalone_runtime
    result = subprocess.run(
        [str(cli), *args],
        cwd=tmp_path,
        env={**env, "RIIR_SERVE": '{"port": 65536}'},
        check=True,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert not result.stderr
    assert all(feature in result.stdout for feature in features)
    assert "--native" not in result.stdout
    assert "--no-native" not in result.stdout
    for name in ("dag-processor", "task-worker", "task-supervisor"):
        assert name not in result.stdout


@pytest.mark.parametrize(
    "args",
    [
        ["dag-processor", "extra"],
        ["task-worker", "db", "1"],
        ["task-worker", "db", "bad", "0" * 32],
        ["task-worker", "db", "1", "bad"],
        ["task-supervisor", "db", "bad", "3"],
        ["task-supervisor", "db", "0" * 32, "-1"],
        ["task-supervisor", "db", "0" * 32, "2147483648"],
    ],
)
def test_child_arguments_checked_before_activation(standalone_runtime, tmp_path, args):
    python, _, env = standalone_runtime
    result = subprocess.run(
        [python, "-m", "riir_airflow", *args],
        cwd=tmp_path,
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert result.returncode == 2
    assert not result.stdout
    assert result.stderr.startswith("error:")


@pytest.mark.parametrize("mode", ["", "Prod", "staging"])
def test_cli_invalid_serve_mode(monkeypatch, capsys, mode):
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "--mode", mode, "serve"])
    cli_app()
    assert capsys.readouterr().out == INVALID_MODE + "\n"


def test_compat_local_dag_collection(tmp_path, compat_runtime):
    _, cli, env = compat_runtime
    folder = tmp_path / "dags"
    folder.mkdir()
    source = folder / "local.py"
    source.write_text(
        "from airflow.sdk import DAG, BaseOperator\n"
        "with DAG('local', schedule=None) as dag:\n"
        "    BaseOperator(task_id='run')\n"
    )

    def run(*args, prefix=()):
        return subprocess.run(
            [*prefix, str(cli), "dags", *args],
            cwd=tmp_path,
            env={**env, "AIRFLOW_HOME": str(tmp_path)},
            capture_output=True,
            text=True,
            timeout=30,
        )

    metric_path = os.environ.get("RIIR_RUNTIME_METRIC")
    timing = tmp_path / "time.txt"
    prefix = ("/usr/bin/time", "-f", "%e %U %S %M", "-o", timing) if metric_path else ()
    table = run("list", prefix=prefix)
    assert table.returncode == 0, table.stderr
    assert "local" in table.stdout and str(source) in table.stdout
    broken = folder / "bad.py"
    broken.write_text(
        "from airflow.sdk import DAG\nraise ValueError('bad definition')\n"
    )
    invalid = folder / "invalid.py"
    invalid.write_text(
        "from pathlib import Path\n"
        "from airflow.sdk import DAG\n"
        "from airflow.exceptions import AirflowFileParseException, FileSyntaxError\n"
        "raise AirflowFileParseException('Invalid DAG', Path(__file__), "
        "[FileSyntaxError(4, 'unexpected token'), FileSyntaxError(None, 'missing value')])\n"
    )
    result = run("list", "--output", "json")
    assert result.returncode == 1, result.stderr
    assert json.loads(result.stdout) == [{"dag_id": "local", "fileloc": str(source)}]
    errors = run("list-import-errors", "--output", "json")
    assert errors.returncode == 1, errors.stderr
    reported = {row["filepath"]: row["error"] for row in json.loads(errors.stdout)}
    assert set(reported) == {str(broken), str(invalid)}
    assert "bad definition" in reported[str(broken)]
    for detail in ("Invalid DAG", "unexpected token", "missing value"):
        assert detail in reported[str(invalid)]

    if metric_path:
        elapsed, user, system, rss = timing.read_text().split()
        wall, user_cpu, system_cpu = map(Decimal, (elapsed, user, system))
        assert user_cpu >= 0 and system_cpu >= 0
        metric = {
            "commit": os.environ["GITHUB_SHA"],
            "workload": "compat-dags-list",
            "wall_ms": int(wall * 1000),
            "cpu_ms": int((user_cpu + system_cpu) * 1000),
            "max_rss_kib": int(rss),
        }
        assert metric["wall_ms"] > 0 and metric["cpu_ms"] > 0
        assert metric["max_rss_kib"] > 0
        Path(metric_path).write_text(json.dumps(metric, indent=2) + "\n")


def test_local_dag_collection(tmp_path, isolated_airflow):
    isolated_airflow("dag_processing/bundles/local.py")
    folder = tmp_path / "dags"
    folder.mkdir()

    def run(command, status, **settings):
        result = subprocess.run(
            [
                sys.executable,
                "-m",
                "riir_airflow",
                "dags",
                command,
                "--output",
                "json",
            ],
            cwd=tmp_path,
            env={
                **{k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")},
                "AIRFLOW_HOME": str(tmp_path),
                **settings,
                "AIRFLOW__CORE__LOAD_EXAMPLES": "False",
            },
            capture_output=True,
            text=True,
            timeout=90,
        )
        assert result.returncode == status, result.stderr
        if command == "list" and status:
            assert "Failed to load all files" in result.stderr
        return json.loads(result.stdout)

    source = "from airflow.sdk import DAG\nprint('loading')\ndag = DAG('{}', schedule=None)\n"
    plain = folder / "plain.py"
    plain.write_text(source.format("plain"))
    (folder / ".airflowignore").write_text("ignored.py\n")
    (folder / "ignored.py").write_text(source.format("ignored"))
    archive = folder / "archive.zip"
    with ZipFile(archive, "w") as z:
        z.writestr("nested/zipped.py", source.format("zipped"))
    valid = [
        {"dag_id": "plain", "fileloc": str(plain)},
        {"dag_id": "zipped", "fileloc": str(archive / "nested/zipped.py")},
    ]
    assert run("list", 0) == valid
    configured = tmp_path / "configured"
    configured.mkdir()
    other = configured / "other.py"
    other.write_text(source.format("other"))
    config = tmp_path / "airflow.cfg"
    config.write_text("[core]\ndags_folder = $AIRFLOW_HOME/configured\n")
    assert run("list", 0) == [{"dag_id": "other", "fileloc": str(other)}]
    assert run("list", 0, AIRFLOW__CORE__DAGS_FOLDER="$AIRFLOW_HOME/dags") == valid
    config.unlink()
    assert run("list-import-errors", 0) == []

    (tmp_path / "airflow_local_settings.py").write_text(
        """
from airflow.exceptions import AirflowClusterPolicySkipDag, AirflowClusterPolicyViolation

__all__ = ["dag_policy", "task_policy", "get_dagbag_import_timeout"]

def get_dagbag_import_timeout(dag_file_path):
    return "invalid" if str(dag_file_path).endswith("timeout.py") else 30

def dag_policy(dag):
    if dag.dag_id == "skip":
        raise AirflowClusterPolicySkipDag()

def task_policy(task):
    if task.task_id == "forbidden":
        raise AirflowClusterPolicyViolation("blocked")
"""
    )
    (folder / "skip.py").write_text(source.format("skip"))
    timeout = folder / "timeout.py"
    timeout.write_text(source.format("timeout"))
    rejected = folder / "rejected.py"
    cycle = folder / "cycle.py"
    operator = "from airflow.providers.standard.operators.empty import EmptyOperator\n"
    rejected.write_text(
        source.format("rejected")
        + operator
        + "EmptyOperator(task_id='forbidden', dag=dag)\n"
    )
    cycle.write_text(
        source.format("cycle")
        + operator
        + """
with dag:
    a = EmptyOperator(task_id="a")
    b = EmptyOperator(task_id="b")
    a >> b >> a
"""
    )
    duplicate = folder / "duplicate.py"
    duplicate.write_text(source.format("plain"))
    broken = folder / "broken.py"
    broken.write_text("# airflow DAG\nraise ValueError('broken source')\n")
    (folder / "invalid.zip").write_bytes(b"invalid")
    rows = run("list", 1)
    assert rows[1:] == valid[1:]
    assert rows[0]["dag_id"] == "plain"
    winner = rows[0]["fileloc"]
    (loser,) = {str(plain), str(duplicate)} - {winner}
    errors = {row["filepath"]: row["error"] for row in run("list-import-errors", 1)}
    assert set(errors) == {
        str(broken),
        loser,
        str(folder / "invalid.zip"),
        str(cycle),
        str(rejected),
        str(timeout),
    }
    assert "AirflowConfigException" in errors[str(timeout)]
    assert "AirflowDagCycleException" in errors[str(cycle)]
    assert errors[str(rejected)] == "AirflowClusterPolicyViolation: blocked"
    assert "ValueError: broken source" in errors[str(broken)]
    assert errors[loser].partition(":")[0] == "AirflowDagDuplicatedIdException"
