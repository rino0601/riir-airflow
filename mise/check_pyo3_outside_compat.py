"""Freeze existing Python call sites outside the Airflow compatibility tree."""

import re
import sys
import tomllib
from collections import Counter
from pathlib import Path

from check_python_dependencies import rust_tokens

POLICY = Path("mise/pyo3-outside-compat.toml")
# Match the PyO3 import/call API spellings, including qualified calls and
# method references. This lexical check deliberately also tracks similarly
# named non-PyO3 methods (e.g. Tower Service::call and PyVisit::call).
PYTHON_CALL = re.compile(r"(?:import|call(?:[0-9]+|_method[0-9]*)?)(?:_bound)?")
OPEN = {"(": ")", "[": "]", "{": "}"}
CLOSE = {close: opening for opening, close in OPEN.items()}
KEYWORDS = {"return", "let", "if", "else", "match", "while", "for", "in", "as", "fn"}


def group_end(tokens, start, pairs):
    """Return the index after a balanced token group."""
    pending = [pairs[tokens[start]]]
    for i in range(start + 1, len(tokens)):
        token = tokens[i]
        if token == pending[-1]:
            pending.pop()
            if not pending:
                return i + 1
        elif token in pairs:
            pending.append(pairs[token])
    raise ValueError("unbalanced Rust call expression")


def receiver_start(tokens, end):
    """Trace a postfix receiver or qualified path backwards, not whole statements."""
    if end == 0:
        return 0
    if tokens[end - 1] == "?":
        return receiver_start(tokens, end - 1)

    last = tokens[end - 1]
    if last in CLOSE or last == ">":
        pairs = CLOSE if last in CLOSE else {**CLOSE, ">": "<"}
        # Reversing this suffix gives the same balanced-group traversal.
        start = end - group_end(tokens[:end][::-1], 0, pairs)
        if start and last in (")", "]", ">"):
            prior = tokens[start - 1]
            if prior == "::":
                return receiver_start(tokens, start - 1)
            if last != ">" and (
                (prior.isidentifier() and prior not in KEYWORDS)
                or prior in (")", "]", ">", "?")
            ):
                return receiver_start(tokens, start)
        return start

    start = end - 1
    if start >= 2 and tokens[start - 2 : start] == ["r", "#"]:
        start -= 2
    if start and tokens[start - 1] in (".", "::"):
        return receiver_start(tokens, start - 1)
    return start


def fingerprint(tokens):
    # Ignore an optional trailing comma in a call's argument list, but not
    # the comma that makes a parenthesized value a single-element tuple.
    normalized = []
    stack = []
    for token in tokens:
        if token in OPEN:
            previous = normalized[-1] if normalized else ""
            call = token == "(" and (
                (previous.isidentifier() and previous not in KEYWORDS)
                or previous in (")", "]", ">", "?")
            )
            stack.append((OPEN[token], call))
        elif stack and token == stack[-1][0]:
            _, call = stack.pop()
            if call and normalized[-1] == ",":
                normalized.pop()
        normalized.append(token)
    return " ".join(normalized)


def call_sites(tokens):
    for i, name in enumerate(tokens):
        if not PYTHON_CALL.fullmatch(name) or i == 0:
            continue
        selector = i - 1
        if i >= 3 and tokens[i - 2 : i] == ["r", "#"]:
            selector = i - 3
        if tokens[selector] not in (".", "::"):
            continue
        start = receiver_start(tokens, selector)
        end = i + 1
        if tokens[end : end + 2] == ["::", "<"]:
            end = group_end(tokens, end + 1, {**OPEN, "<": ">"})
        if tokens[end : end + 1] == ["("]:
            end = group_end(tokens, end, OPEN)
        yield fingerprint(tokens[start:end])


def main():
    with POLICY.open("rb") as file:
        allowed = Counter(
            (path, expression)
            for path, expressions in tomllib.load(file)["calls"].items()
            for expression in expressions
        )
    actual = Counter(
        (path.as_posix(), expression)
        for path in sorted(Path("src").rglob("*.rs"))
        if not path.is_relative_to("src/compat")
        for expression in call_sites(rust_tokens(path.read_text()))
    )
    for differences, message in (
        (actual - allowed, "unapproved Python call outside src/compat"),
        (allowed - actual, "unused Python call allowance; remove it"),
    ):
        for (path, expression), count in sorted(differences.items()):
            print(f"{path}: {message} ({count}): {expression}", file=sys.stderr)
    return int(actual != allowed)


if __name__ == "__main__":
    sys.exit(main())
