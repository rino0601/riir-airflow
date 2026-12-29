import subprocess
import sys
from pathlib import Path

import pytest

METRIC = Path(__file__).resolve().parents[1] / "mise/tasks/metric"
CODE = "x = 1\n"
RUST = "fn f() {}\n"
CHECKER = "mise/check_python_dependencies.py"


@pytest.fixture
def repo(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)

    def git(*args):
        subprocess.run(["git", *args], check=True)

    git("init", "-q")
    git("config", "user.email", "test@example.org")
    git("config", "user.name", "Test")
    return git


def write(name, text):
    path = Path(name)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def commit(git):
    git("add", ".")
    git("commit", "-qm", "fixture", "--allow-empty")


def metric(score):
    output = subprocess.check_output([sys.executable, METRIC], text=True)
    assert f"Change score: {score:+d}" in output.splitlines(), output
    return output


@pytest.mark.parametrize(
    "name,before,after,score",
    [
        ("src/a.rs", "", RUST * 100, -100),
        ("test/a.py", "", CODE * 100, -100),
        ("src/compat/a.rs", "", RUST * 100, -200),
        ("python/a.py", "", CODE * 100, -400),
        ("src/a.rs", RUST * 100, "", 100),
        ("src/a.rs", RUST, RUST + "// text", -101),
        ("src/compat/a.rs", RUST, RUST + "// text", -102),
        ("python/a.py", CODE, CODE + "# text", -104),
        ("test/a.py", CODE, "x = 1 # text", -100),
        ("src/a.rs", RUST + "// text", RUST, 1),
        ("src/compat/a.rs", RUST, "/* a\n b */\n" + RUST, 0),
        ("python/a.py", "# a\n" + CODE, CODE, 0),
        ("uv.lock", "", CODE, 0),
        ("Cargo.lock", CODE, "", 0),
        ("src/a.py", "import airflow.models", "import os", 1000),
        (CHECKER, "", CODE, -5001),
        (CHECKER, CODE, "", 1),
        ("task", "", "#!/usr/bin/env bash\n\n# head\necho '#' # text", -103),
        ("task", "", "#!/usr/bin/python3\n# head\nx = '''\n# string\n'''", -4),
        ("a.rs", "", 'let s = r#"// " /*"#; /* a\n\n/* b */ */ // c', -303),
        ("a.toml", "", 'value = "#" # text', -101),
        ("doc.md", "", "# Heading\n<!-- text -->", -2),
    ],
)
def test_score(repo, name, before, after, score):
    write(name, before)
    commit(repo)
    repo("update-ref", "refs/remotes/origin/main", "HEAD")
    write(name, after)
    metric(score)


def test_history_and_mixed_worktree(repo):
    write("old", "original")
    write("fixture", "old")
    commit(repo)
    for index in range(5):
        if index == 0:
            write("single", "first")
        write("hot", str(index))
        write("uv.lock", str(index))
        commit(repo)
    repo("update-ref", "refs/remotes/origin/main", "HEAD")
    write("old", "committed")
    write("hot", "changed")
    write("uv.lock", "ignored")
    commit(repo)
    assert "5/5 * hot" in metric(-100)
    write("hot", "4")
    write("single", "other")
    metric(-20)
    write("single", "first")
    write("staged", "a\nb")
    repo("add", "staged")
    repo("rm", "fixture")
    write("fixture", "recreated\nline")
    write("old", "unstaged\nline")
    write("unknown.extension", "untracked")
    Path("binary").write_bytes(b"\0abc")
    output = metric(-5)
    assert "Recent main PRs: 5/5" in output
    assert "uv.lock" not in output
