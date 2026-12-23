import subprocess
import sys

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


@pytest.mark.parametrize("mode", ["", "Prod", "staging"])
def test_cli_invalid_serve_mode(monkeypatch, capsys, mode):
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "--mode", mode, "serve"])
    cli_app()
    assert capsys.readouterr().out == INVALID_MODE + "\n"
