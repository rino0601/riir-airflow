import sys

import pytest
from riir_airflow.__main__ import cli_app
from riir_airflow.configuration import Settings

INVALID_MODE = "Invalid parameter. Use 'prod' or 'dev'."


def test_settings_default_mode(monkeypatch):
    monkeypatch.delenv("RIIR_MODE", raising=False)
    assert Settings().mode == "dev"


def test_settings_prod_mode(monkeypatch):
    monkeypatch.setenv("RIIR_MODE", "prod")
    assert Settings().mode == "prod"


def test_settings_explicit_mode_wins(monkeypatch):
    monkeypatch.setenv("RIIR_MODE", "prod")
    assert Settings(mode="dev").model_dump() == {"mode": "dev"}


def test_cli_app_delegates_arguments_to_rust(monkeypatch):
    calls = []

    def record(args, program):
        calls.append((args, program))

    monkeypatch.setattr("riir_airflow.__main__.cli_entry", record)
    monkeypatch.setattr(
        sys,
        "argv",
        ["riir-airflow", "--mode", "prod", "serve", "--port", "8081"],
    )
    cli_app()
    assert calls == [(["--mode", "prod", "serve", "--port", "8081"], "riir-airflow")]


def test_cli_mode_show(monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "--mode", "prod", "show"])
    cli_app()
    assert capsys.readouterr().out == "show \"settings.mode='prod'\"\n"


@pytest.mark.parametrize("mode", ["", "-1", "-.5", "can't", "both'\"", "한글\n\t\\"])
def test_cli_show_preserves_mode_repr(monkeypatch, capsys, mode):
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "--mode", mode, "show"])
    cli_app()
    assert capsys.readouterr().out == f'show "settings.mode={mode!r}"\n'


def test_cli_default_mode_show(monkeypatch, capsys):
    monkeypatch.delenv("RIIR_MODE", raising=False)
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "show"])
    cli_app()
    assert capsys.readouterr().out == "show \"settings.mode='dev'\"\n"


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
        (["-h"], ["--mode", "serve", "show"]),
        (["serve", "--help"], ["--port"]),
        (["show", "--help"], ["show", "--help"]),
    ],
)
def test_cli_help(monkeypatch, capsys, args, features):
    monkeypatch.setenv("RIIR_SERVE", '{"port": 65536}')
    monkeypatch.setattr(sys, "argv", ["riir-airflow", *args])
    with pytest.raises(SystemExit) as exc:
        cli_app()
    assert exc.value.code == 0
    output = capsys.readouterr()
    assert not output.err
    assert all(feature in output.out for feature in features)
    assert "--native" not in output.out
    assert "--no-native" not in output.out


@pytest.mark.parametrize("mode", ["", "Prod", "staging"])
def test_cli_invalid_serve_mode(monkeypatch, capsys, mode):
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "--mode", mode, "serve"])
    cli_app()
    assert capsys.readouterr().out == INVALID_MODE + "\n"
