import subprocess
import sys

from riir_airflow import __version__, version


def test_dunder_version_matches_version() -> None:
    assert __version__ == version()


def test_cli_version() -> None:
    result = subprocess.run(
        [sys.executable, "-m", "riir_airflow", "--version"],
        check=True,
        capture_output=True,
        text=True,
    )
    assert result.stdout == f"riir-airflow {version()}\n"
    assert result.stderr == ""
