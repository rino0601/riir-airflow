"""Map the pinned Airflow sources to Rust modules without fetching upstream."""

import sys
from pathlib import Path

from check_python_dependencies import rust_tokens

ROOT = Path("src/compat/python")


def rust_path(source):
    if source.name == "__init__.py":
        return source.with_name("mod.rs")
    return source.with_suffix(".rs")


def violations():
    manifest = Path("mise/compat-python-layout.txt").read_text().splitlines()
    allowed = {
        ROOT / rust_path(Path(line))
        for line in manifest
        if line and not line.startswith("#")
    }
    for path in sorted(ROOT.rglob("*.rs")):
        if path not in allowed:
            yield f"{path}: outside the approved Airflow 3.4.0 layout"
            continue
        if path != ROOT / "mod.rs":
            parent = path.parent.parent if path.name == "mod.rs" else path.parent
            if not (parent / "mod.rs").is_file():
                yield f"{path}: missing parent package {parent / 'mod.rs'}"
        tokens = rust_tokens(path.read_text())
        for i, token in enumerate(tokens):
            # Rust raw identifiers such as r#loop occupy three tokens.
            end = i + (4 if tokens[i + 1 : i + 3] == ["r", "#"] else 2)
            if token == "mod" and tokens[end : end + 1] != [";"]:
                yield f"{path}: inline modules must use their Airflow source files"
            if (
                token == "path"
                and tokens[i + 1 : i + 2] == ["="]
                and tokens[i - 1] in ("[", ",")
            ):
                yield f"{path}: module path overrides are not allowed"


if __name__ == "__main__":
    errors = list(violations())
    for error in errors:
        print(error, file=sys.stderr)
    sys.exit(bool(errors))
