import subprocess

from riir_airflow import version


def test_dunder_version_matches_version(standalone_runtime, tmp_path) -> None:
    python, _, env = standalone_runtime
    subprocess.run(
        [
            str(python),
            "-I",
            "-c",
            "import riir_airflow; "
            "assert riir_airflow.__version__ == riir_airflow.version()",
        ],
        cwd=tmp_path,
        env=env,
        check=True,
        timeout=30,
    )


def test_cli_version(standalone_runtime, tmp_path) -> None:
    python, _, env = standalone_runtime
    result = subprocess.run(
        [str(python), "-I", "-m", "riir_airflow", "--version"],
        cwd=tmp_path,
        env=env,
        timeout=30,
        check=True,
        capture_output=True,
        text=True,
    )
    assert result.stdout == f"riir-airflow {version()}\n"
    assert result.stderr == ""
