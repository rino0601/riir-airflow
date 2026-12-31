import json
import subprocess
import sys
from pathlib import Path

import pytest

TASK = Path(__file__).resolve().parents[1] / "mise/tasks/metric-runtime"


def metric(commit, wall, files, calls):
    return {
        "commit": commit,
        "workload": "compat-dags-list",
        "wall_ms": wall,
        "cpu_ms": 310,
        "max_rss_kib": 100352,
        "upstream_execution": {
            "workload": "dag-probe",
            "airflow": {"file_count": 99, "call_events": 999, "files": {}},
            "riir": {"file_count": len(files), "call_events": calls, "files": files},
        },
    }


def report(tmp_path, base, current):
    before = tmp_path / "base.json"
    after = tmp_path / "current.json"
    if base:
        before.write_text(json.dumps(base))
    after.write_text(json.dumps(current))
    return subprocess.check_output(
        [sys.executable, TASK, "abc", before, "def", after], text=True
    )


def test_runtime_changes(tmp_path):
    base = metric("abc", 420, {"old.py": 1, "same.py": 9}, 10)
    current = metric("def", 380, {"new.py": 5, "same.py": 7, "extra.py": 1}, 13)
    current.update(cpu_ms=280, max_rss_kib=126976)
    output = report(tmp_path, base, current)
    assert "abc" in output and "def" in output
    assert "| Wall time (ms) | 420 | 380 | -40 | -9.5% | 0 |" in output
    assert "| CPU time (ms) | 310 | 280 | -30 | -9.7% | 0 |" in output
    assert "| Max RSS (KiB) | 100352 | 126976 | +26624 | +26.5% | -2400 |" in output
    assert "| Upstream files | 2 | 3 | +1 | +50.0% | -1000 |" in output
    assert "| Upstream call events | 10 | 13 | +3 | +30.0% | -15 |" in output
    assert "| Metric | Base | Current | Delta | Change | Penalty |" in output
    assert "Runtime penalty: -3415" in output.splitlines()
    added, removed = output.split("Removed RIIR upstream files")
    assert "new.py" in added and "extra.py" in added and "old.py" in removed
    assert "same.py" not in output


def test_zero_baseline(tmp_path):
    output = report(tmp_path, metric("abc", 1, {}, 0), metric("def", 2, {"x.py": 1}, 1))
    assert "| Upstream files | 0 | 1 | +1 | N/A | -1000 |" in output


@pytest.mark.parametrize(
    "case", ["missing", "invalid", "base", "current", "cli", "probe"]
)
def test_unavailable_comparison(tmp_path, case):
    base = metric("abc", 420, {}, 0)
    current = metric("def", 380, {}, 0)
    if case == "missing":
        base = None
    elif case == "invalid":
        base["max_rss_kib"] = -1
    elif case == "base":
        base["commit"] = "other"
    elif case == "current":
        current["commit"] = "other"
    elif case == "cli":
        base["workload"] = "other"
    else:
        base["upstream_execution"]["workload"] = "other"
    output = report(tmp_path, base, current)
    assert "Comparison unavailable" in output
    assert "| Metric |" not in output
    assert "Runtime penalty: N/A" in output.splitlines()


@pytest.mark.parametrize(
    "rss_delta, expected",
    [(0, 0), (2047, 0), (2048, 0), (2049, 0), (2059, -1), (3072, -100)],
)
def test_rss_allowance(tmp_path, rss_delta, expected):
    base = metric("abc", 420, {}, 0)
    current = metric("def", 420, {}, 0)
    current["max_rss_kib"] += rss_delta
    assert (
        f"Runtime penalty: {expected}" in report(tmp_path, base, current).splitlines()
    )


def test_reductions_and_slower_times_do_not_score(tmp_path):
    base = metric("abc", 420, {"old.py": 10}, 10)
    current = metric("def", 500, {}, 0)
    current.update(cpu_ms=400, max_rss_kib=90000)
    output = report(tmp_path, base, current)
    assert "Runtime penalty: 0" in output.splitlines()
    for line in output.splitlines():
        if line.startswith("| ") and "Metric" not in line:
            assert line.endswith("| 0 |")
