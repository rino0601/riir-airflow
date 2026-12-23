"""Black-box checks of the supervisor process title on Linux."""

import base64
import json
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]

pytestmark = pytest.mark.skipif(
    not sys.platform.startswith("linux"),
    reason="process title is observed through /proc on Linux",
)


@pytest.mark.parametrize("case", ["default", "custom", "env"])
def test_supervisor_process_title(tmp_path, case):
    output = tmp_path / f"{case}.json"
    result = subprocess.run(
        [sys.executable, "-m", "test.probes.process_title", case, str(output)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    observed = json.loads(output.read_text())
    title = observed["title"].encode()
    cmdline = base64.b64decode(observed["cmdline"])
    assert "dag_path is required" in observed["error"]
    assert cmdline[: len(title) + 1] == title + b"\0"
    if case == "custom":
        assert title == b"L" * 500
    else:
        assert title.startswith(b"airflow supervisor: ")
    assert observed["comm_before"] == observed["comm_after"]
    assert observed["env_ok"] is True
