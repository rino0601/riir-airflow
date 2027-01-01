import os
import sqlite3
import subprocess
import sys
from collections.abc import Mapping
from contextlib import closing
from importlib.util import find_spec
from pathlib import Path

import pytest

# `uv run pytest`로 바로 실행해도 mise run configure와 같은 Airflow 설정을 사용한다.
_project_root = Path(__file__).resolve().parents[1]
_venv = _project_root / ".venv"
os.environ.setdefault("SQLALCHEMY_SILENCE_UBER_WARNING", "1")
os.environ.setdefault("AIRFLOW_HOME", str(_venv / "airflow"))
os.environ.setdefault("AIRFLOW__LOGGING__LOGGING_LEVEL", "INFO")
os.environ.setdefault("AIRFLOW__CORE__DAGS_FOLDER", str(_venv / "dags"))
os.environ.setdefault("AIRFLOW__CORE__LOAD_EXAMPLES", "False")

_MIGRATION_PATH_SETTINGS = frozenset(
    {
        "AIRFLOW__CORE__DAGS_FOLDER",
        "AIRFLOW__DATABASE__SQL_ALCHEMY_CONN",
    }
)


class MigratedDatabaseFactory:
    def __init__(self, root: Path):
        self._root = root
        self._templates: dict[tuple[tuple[str, str], ...], Path] = {}

    def _key(self, env: Mapping[str, str]) -> tuple[tuple[str, str], ...]:
        return tuple(
            sorted(
                (name, value)
                for name, value in env.items()
                if name.startswith("AIRFLOW__") and name not in _MIGRATION_PATH_SETTINGS
            )
        )

    def _migrate(self, home: Path, env: Mapping[str, str]) -> Path:
        home.mkdir(parents=True, exist_ok=True)
        (home / "dags").mkdir(exist_ok=True)
        database = home / "airflow.db"
        result = subprocess.run(
            [sys.executable, "-m", "airflow", "db", "migrate"],
            env=env,
            cwd=home,
            capture_output=True,
            text=True,
            timeout=90,
        )
        assert result.returncode == 0, result.stdout + result.stderr
        return database

    def fresh(self, home: Path, env: Mapping[str, str]) -> Path:
        case_env = dict(env)
        case_env.update(
            AIRFLOW_HOME=str(home),
            AIRFLOW__CORE__DAGS_FOLDER=str(home / "dags"),
            AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{home / 'airflow.db'}",
        )
        return self._migrate(home, case_env)

    def template_for(self, env: Mapping[str, str]) -> Path:
        key = self._key(env)
        template = self._templates.get(key)
        if template is None:
            template = self.fresh(self._root / f"template-{len(self._templates)}", env)
            self._templates[key] = template
        return template

    def prepare(self, home: Path, env: Mapping[str, str]) -> Path:
        template = self.template_for(env)
        home.mkdir(parents=True, exist_ok=True)
        database = home / "airflow.db"
        with (
            closing(sqlite3.connect(template)) as source,
            closing(sqlite3.connect(database)) as target,
        ):
            source.backup(target)
        return database


@pytest.fixture(scope="session")
def migrated_db_factory(tmp_path_factory):
    return MigratedDatabaseFactory(tmp_path_factory.mktemp("airflow-migrated"))


@pytest.fixture(scope="session")
def standalone_runtime(tmp_path_factory):
    """Install the same wheel as the normal suite, without any dependencies."""
    return _wheel_runtime(tmp_path_factory.mktemp("standalone-runtime"))


@pytest.fixture(scope="session")
def compat_runtime(tmp_path_factory):
    return _wheel_runtime(tmp_path_factory.mktemp("compat-runtime"), compat=True)


def _wheel_runtime(root, *, compat=False):
    wheel = os.environ.get("RIIR_TEST_WHEEL")
    if not wheel:
        # Direct pytest invocations may not have been given a build artifact.
        # The mise test/check tasks supply one and never build a second wheel.
        subprocess.run(
            ["uv", "build", "--wheel", "--out-dir", str(root)],
            cwd=_project_root,
            check=True,
            timeout=600,
        )
        (wheel_path,) = root.glob("riir_airflow-*.whl")
        wheel = str(wheel_path)
    env = {
        key: value
        for key, value in os.environ.items()
        if not key.upper().startswith(("PYTHON", "AIRFLOW", "RIIR_"))
        and key.upper() != "VIRTUAL_ENV"
    }
    runtime = root / "venv"
    subprocess.run(
        ["uv", "venv", "--python", sys.executable, str(runtime)],
        cwd=root,
        env=env,
        check=True,
        timeout=60,
    )
    scripts = runtime / ("Scripts" if os.name == "nt" else "bin")
    python = scripts / ("python.exe" if os.name == "nt" else "python")
    cli = scripts / ("riir-airflow.exe" if os.name == "nt" else "riir-airflow")
    subprocess.run(
        [
            "uv",
            "pip",
            "install",
            "--python",
            str(python),
            *([] if compat else ["--offline"]),
            str(Path(wheel).resolve()) + ("[compat]" if compat else ""),
        ],
        cwd=root,
        env=env,
        check=True,
        timeout=60,
    )
    result = subprocess.run(
        [
            str(python),
            "-I",
            "-c",
            "from importlib.metadata import distributions; "
            "print(sorted(d.metadata['Name'] for d in distributions()))",
        ],
        cwd=root,
        env=env,
        check=True,
        capture_output=True,
        text=True,
        timeout=30,
    )
    if compat:
        assert "apache-airflow" not in result.stdout.lower().replace("_", "-")
    else:
        assert result.stdout.strip() == "['riir-airflow']"
    return python, cli, env


@pytest.fixture
def isolated_airflow(tmp_path):
    def without(relative_path):
        package = Path(find_spec("airflow").origin).parent
        overlay = tmp_path / "airflow"
        for excluded in Path(relative_path).parts:
            if not overlay.exists():
                overlay.mkdir()
                for entry in package.iterdir():
                    if entry.name not in (excluded, "__pycache__"):
                        (overlay / entry.name).symlink_to(entry)
            elif (overlay / excluded).is_symlink():
                (overlay / excluded).unlink()
            package /= excluded
            overlay /= excluded
        return package, overlay

    return without


@pytest.fixture(scope="session")
def provider_runtime(tmp_path_factory):
    root = tmp_path_factory.mktemp("provider-runtime")
    python, cli, env = _wheel_runtime(root, compat=True)
    excluded = {"apache-airflow", "apache-airflow-core", "apache-airflow-task-sdk"}
    subprocess.run(
        [
            "uv",
            "sync",
            "--frozen",
            "--inexact",
            "--no-install-project",
            *(f"--no-install-package={name}" for name in sorted(excluded)),
        ],
        cwd=_project_root,
        env=dict(env, UV_PROJECT_ENVIRONMENT=str(root / "venv")),
        check=True,
        timeout=120,
    )
    installed = subprocess.check_output(
        [
            str(python),
            "-I",
            "-c",
            "from importlib.metadata import distributions; "
            "print(*(d.name.lower().replace('_','-') for d in distributions()))",
        ],
        env=env,
        text=True,
        timeout=30,
    ).split()
    assert excluded.isdisjoint(installed)
    assert "apache-airflow-providers-standard" in installed
    return python, cli, env
