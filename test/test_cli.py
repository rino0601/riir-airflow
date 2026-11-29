import sys

import pytest
from riir_airflow.__main__ import cli_app
from riir_airflow.cli.serve import INVALID_MODE, Serve
from riir_airflow.cli.show import Show
from riir_airflow.configuration import Settings, get_settings


def test_settings_default_mode(monkeypatch):
    monkeypatch.delenv("RIIR_MODE", raising=False)
    assert Settings().mode == "dev"


def test_settings_prod_mode(monkeypatch):
    monkeypatch.setenv("RIIR_MODE", "prod")
    assert Settings().mode == "prod"


def test_settings_explicit_mode_wins(monkeypatch):
    monkeypatch.setenv("RIIR_MODE", "prod")
    assert Settings(mode="dev").model_dump() == {"mode": "dev"}


def test_show_cli_cmd(capsys):
    Show().cli_cmd()
    output = capsys.readouterr().out
    assert "dev" in output
    assert output == "show \"settings.mode='dev'\"\n"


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


def test_cli_mode_prod_serve(monkeypatch):
    calls = []
    monkeypatch.setattr(
        Serve, "_run_server", lambda self, mode, port: calls.append((mode, port))
    )
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "--mode", "prod", "serve"])
    cli_app()
    assert calls == [("prod", None)]


def test_cli_mode_dev_serve(monkeypatch):
    calls = []
    monkeypatch.setattr(
        Serve, "_run_server", lambda self, mode, port: calls.append((mode, port))
    )
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "--mode", "dev", "serve"])
    cli_app()
    assert calls == [("dev", None)]


@pytest.mark.parametrize(
    ("env_serve", "mode_args", "port_args", "expected"),
    [
        (None, [], [], ("dev", None)),
        ('{"PORT":"1_000.0"}', [], [], ("dev", 1000)),
        ('{"port":1000,"PORT":0}', [], [], ("dev", 0)),
        ('{"port":1000}', [], ["--port=null"], ("dev", None)),
        ('{"native":true,"port":1000}', [], ["--port=+80"], ("dev", 80)),
        ("invalid JSON", ["--mode", "prod"], [], ("prod", None)),
    ],
)
def test_cli_resolves_serve_port(
    monkeypatch, env_serve, mode_args, port_args, expected
):
    if env_serve is None:
        monkeypatch.delenv("RIIR_SERVE", raising=False)
    else:
        monkeypatch.setenv("RIIR_SERVE", env_serve)
    calls = []
    monkeypatch.setattr(
        Serve, "_run_server", lambda self, mode, port: calls.append((mode, port))
    )
    monkeypatch.setattr(sys, "argv", ["riir-airflow", *mode_args, "serve", *port_args])
    cli_app()
    assert calls == [expected]


def test_environment_serve_uses_environment_mode_and_port(monkeypatch):
    monkeypatch.setenv("RIIR_MODE", "prod")
    monkeypatch.setenv("RIIR_SERVE", '{"port": 12345}')
    calls = []
    monkeypatch.setattr(
        Serve, "_run_server", lambda self, mode, port: calls.append((mode, port))
    )
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "serve"])
    cli_app()
    assert calls == [("prod", 12345)]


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


def test_cli_restores_settings_context_on_error(monkeypatch):
    initial_settings = get_settings()

    def fail(self, mode, port):
        assert mode == "prod"
        assert port is None
        assert get_settings().mode == "prod"
        raise RuntimeError("server failed")

    monkeypatch.setenv("RIIR_MODE", "dev")
    monkeypatch.setattr(Serve, "_run_server", fail)
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "--mode=prod", "serve"])
    with pytest.raises(RuntimeError, match="server failed"):
        cli_app()
    assert get_settings() is initial_settings


@pytest.mark.parametrize("mode", ["", "Prod", "staging"])
def test_cli_invalid_serve_mode(monkeypatch, capsys, mode):
    monkeypatch.setattr(sys, "argv", ["riir-airflow", "--mode", mode, "serve"])
    cli_app()
    assert capsys.readouterr().out == INVALID_MODE + "\n"
