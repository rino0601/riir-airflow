"""Reject Python imports and calls outside the compatibility tree."""

import re
import sys
from pathlib import Path

from check_python_dependencies import rust_tokens

# Match the PyO3 import/call API spellings, including qualified calls and
# method references. This lexical check deliberately also tracks similarly
# named non-PyO3 methods (e.g. Tower Service::call and PyVisit::call).
PYTHON_CALL = re.compile(r"(?:import|call(?:[0-9]+|_method[0-9]*)?)(?:_bound)?")


def call_sites(tokens):
    for i, name in enumerate(tokens):
        if not PYTHON_CALL.fullmatch(name) or i == 0:
            continue
        selector = i - 1
        if i >= 3 and tokens[i - 2 : i] == ["r", "#"]:
            selector = i - 3
        if tokens[selector] not in (".", "::"):
            continue
        yield name


def main():
    failed = False
    for path in sorted(Path("src").rglob("*.rs")):
        if path.is_relative_to("src/compat"):
            continue
        for name in call_sites(rust_tokens(path.read_text())):
            print(f"{path}: Python call outside src/compat: {name}", file=sys.stderr)
            failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
