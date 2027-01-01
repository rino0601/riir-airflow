"""Exercise the layout command against partial source trees."""

import subprocess
import sys
from pathlib import Path

import pytest

CHECKER = Path("mise/check_compat_python_layout.py").resolve()


def check(tmp_path, files):
    (tmp_path / "mise").mkdir()
    manifest = Path("mise/compat-python-layout.txt")
    (tmp_path / manifest).write_bytes(manifest.read_bytes())
    for name, content in files.items():
        path = tmp_path / "src/compat/python" / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)
    return subprocess.run(
        [sys.executable, str(CHECKER)],
        cwd=tmp_path,
        capture_output=True,
        text=True,
        timeout=30,
    )


def test_partial_port(tmp_path):
    result = check(
        tmp_path,
        {
            "mod.rs": "pub mod sdk; // mod fake {}",
            "sdk/mod.rs": "mod definitions;",
            "sdk/definitions/mod.rs": "mod dag; mod r#loop;",
            "sdk/definitions/loop.rs": "",
            "sdk/definitions/dag.rs": 'const EXAMPLE: &str = "mod example {}";',
        },
    )
    assert result.returncode == 0, result.stderr


@pytest.mark.parametrize(
    "path",
    [
        "async_support.rs",
        "decorators/mod.rs",
        "lineage/mod.rs",
        "sdk.rs",
        "plugins_manager/mod.rs",
        "plugins_manager/ui.rs",
        "sdk/definitions/dag.rs",
    ],
)
def test_unmapped_or_missing_parent(tmp_path, path):
    result = check(tmp_path, {"mod.rs": "", path: ""})
    assert result.returncode != 0
    assert path in result.stderr


@pytest.mark.parametrize(
    "source",
    [
        "mod r#loop {}",
        "pub(crate) mod sdk\n{}",
        '#[path = "configuration.rs"] mod sdk;',
    ],
)
def test_module_shape(tmp_path, source):
    result = check(tmp_path, {"mod.rs": source})
    assert result.returncode != 0
    assert "mod.rs" in result.stderr


@pytest.mark.parametrize(
    "path",
    [
        "migrations/mod.rs",
        "example_dags/mod.rs",
        "sdk/definitions/_internal/mod.rs",
        "sdk/definitions/_internal/setup_teardown.rs",
    ],
)
def test_unapproved_airflow_sources(tmp_path, path):
    files = {"mod.rs": "", "sdk/mod.rs": "", "sdk/definitions/mod.rs": "", path: ""}
    if path.endswith("/setup_teardown.rs"):
        files["sdk/definitions/_internal/mod.rs"] = ""
    result = check(tmp_path, files)
    assert result.returncode != 0
    assert f"{path}: outside the approved" in result.stderr
