"""Black-box checks of the dependency policy command."""

import subprocess
import sys
from pathlib import Path

import pytest

CHECKER = Path("mise/check_python_dependencies.py").resolve()


@pytest.fixture
def policy_project(tmp_path):
    (tmp_path / "mise").mkdir()
    (tmp_path / "mise/python-dependencies.toml").write_text(
        '[packages]\nattrs = ["attr", "attrs"]\n'
    )
    (tmp_path / "python").mkdir()
    (tmp_path / "python/runtime.py").write_text("import attr\n")
    (tmp_path / "src").mkdir()
    (tmp_path / "pyproject.toml").write_text(
        '[project]\nname = "example"\ndependencies = []\n'
        '[dependency-groups]\ndev = ["pytest"]\n'
    )
    return tmp_path


def check(project):
    return subprocess.run(
        [sys.executable, str(CHECKER)],
        cwd=project,
        capture_output=True,
        text=True,
        timeout=30,
    )


def test_allowed_dependencies_and_user_code(policy_project):
    (policy_project / "src/runtime.rs").write_text(
        'fn run() { py.import("json"); py.import("attrs"); }\n'
        '// py.import("unapproved");\n'
    )
    (policy_project / "dags").mkdir()
    (policy_project / "dags/example.py").write_text("import unapproved\n")
    assert check(policy_project).returncode == 0


@pytest.mark.parametrize(
    ("path", "source", "message"),
    [
        (
            "python/runtime.py",
            "from unapproved.submodule import name\n",
            "unapproved Python import: unapproved.submodule",
        ),
        (
            "python/runtime.py",
            "from importlib import import_module as load\nload('unapproved')\n",
            "unapproved Python import: unapproved",
        ),
        (
            "src/runtime.rs",
            'fn run() { py.import(r#"unapproved"#); }',
            "unapproved Python import: unapproved",
        ),
        (
            "src/runtime.rs",
            'fn run() { PyModule::import(py, "unapproved"); }',
            "unapproved Python import: unapproved",
        ),
        (
            "src/runtime.rs",
            'fn run() { loader.call_method1("import_module", ("unapproved",)); }',
            "unapproved Python import: unapproved",
        ),
        (
            "src/runtime.rs",
            'const MOD: &str = "unapproved"; fn run() { py.import(MOD); }',
            "unapproved Python import: unapproved",
        ),
        (
            "src/runtime.rs",
            'fn run() { loader.call_method1("import_string", ("unapproved.Thing",)); }',
            "unapproved Python import: unapproved.Thing",
        ),
        (
            "src/runtime.rs",
            'fn run() { attr(py, "unapproved", "Thing"); }',
            "unapproved Python import: unapproved",
        ),
        (
            "src/runtime.rs",
            'fn run() { for name in ["attrs", "unapproved"] { py.import(name); } }',
            "unapproved Python import: unapproved",
        ),
        (
            "src/runtime.rs",
            "fn run() { py.import(get_module()); }",
            "unresolved Python import",
        ),
        (
            "pyproject.toml",
            '[project]\nname = "example"\ndependencies = ["Unapproved[extra]>=1"]\n',
            "unapproved Python dependency: unapproved",
        ),
    ],
)
def test_reject_new_dependency(policy_project, path, source, message):
    with (policy_project / path).open("a" if path != "pyproject.toml" else "w") as file:
        file.write(source)
    result = check(policy_project)
    assert result.returncode != 0
    assert message in result.stderr


def test_remove_unused_allowlist_entry(policy_project):
    (policy_project / "python/runtime.py").write_text("import sys\n")
    result = check(policy_project)
    assert result.returncode != 0
    assert "unused dependency: attrs" in result.stderr
