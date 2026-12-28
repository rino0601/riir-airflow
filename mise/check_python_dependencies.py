"""Check RIIR-owned Python imports and runtime requirements against #220."""

import ast
import re
import sys
import tomllib
from collections import Counter, defaultdict
from pathlib import Path

# Tokenize the Rust constructs relevant to import calls, ignoring comments and
# keeping quoted strings atomic (including raw strings). This is a source check,
# not a full Rust compiler or a resolver for user-provided module paths.
RUST_TOKEN = re.compile(
    r"(?P<comment>//[^\n]*|/\*.*?\*/)"
    r'|(?P<raw>r(?P<hash>\#*)".*?"(?P=hash))'
    r'|(?P<string>"(?:\\.|[^"\\])*")'
    r"|(?P<ident>[a-zA-Z_]\w*)|::|[^\s]",
    re.DOTALL,
)
MODULE_NAME = re.compile(r"[a-zA-Z_]\w*(?:\.[a-zA-Z_]\w*)*")
REQUIREMENT_NAME = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9._-]*")
# Existing helpers all take the Python module as their second argument.
RUST_IMPORT_HELPERS = {"attr", "object", "sym", "symbol"}
RUST_IMPORT_METHODS = {'"import_module"', '"__import__"', '"import_string"'}


def normalize(name):
    return re.sub(r"[-_.]+", "-", name).lower()


def rust_tokens(source):
    return [
        match.group()
        for match in RUST_TOKEN.finditer(source)
        if match.group("comment") is None
    ]


def string_literal(token):
    if token.startswith('"'):
        return token[1:-1]
    if token.startswith('r"') or token.startswith("r#"):
        return token[token.index('"') + 1 : token.rindex('"')]
    return None


def arguments(tokens, start):
    """Yield the outer call's argument tokens, keeping nested calls intact."""
    depth = 0
    arg = []
    for i in range(start, len(tokens)):
        token = tokens[i]
        if token == ")" and depth == 0:
            yield arg
            return
        if token == "," and depth == 0:
            yield arg
            arg = []
            continue
        if token in ("(", "[", "{"):
            depth += 1
        elif token in (")", "]", "}"):
            depth -= 1
        arg.append(token)


def rust_constants(tokens):
    constants = defaultdict(set)
    for i, token in enumerate(tokens):
        if token not in ("const", "static") or i + 2 >= len(tokens):
            continue
        if tokens[i + 2] != ":":
            continue
        end = i + 2
        depth = 0
        while end < len(tokens):
            part = tokens[end]
            if depth == 0 and part in ("=", ";", "{"):
                break
            if part == "[":
                depth += 1
            elif part == "]":
                depth -= 1
            end += 1
        if end + 1 < len(tokens) and tokens[end] == "=":
            value = string_literal(tokens[end + 1])
            if value is not None and MODULE_NAME.fullmatch(value):
                constants[tokens[i + 1]].add(value)
            elif tokens[end + 1] == "[":
                for item in tokens[end + 2 : tokens.index("]", end + 2)]:
                    value = string_literal(item)
                    if value is not None and MODULE_NAME.fullmatch(value):
                        constants[tokens[i + 1]].add(value)
    return constants


# Dynamic calls at existing boundaries: the corresponding modules are selected
# by RIIR's compatibility code or passed through its literal import helpers.
# New unresolved calls must be reviewed rather than silently ignored.
DAG_CONFIG_IMPORT = (
    "src/compat/python/sdk/definitions/dag.rs",
    "attr",
    "module",
)
DYNAMIC_RUST_IMPORTS = {
    # Configured objects previously covered by the global import_string exemption.
    ("src/compat/objects.rs", '"import_module"', "& module"),
    (
        "src/compat/providers_discovery.rs",
        "import",
        'format ! ( "{}.providers_discovery" , module . name ( ) ? )',
    ),
    ("src/compat/python/sdk/definitions/decorators/mod.rs", "import", "target"),
    ("src/compat/python/executors/base_executor.rs", "attr", "module"),
    ("src/compat/python/executors/base_executor.rs", "import", "module"),
    ("src/compat/python/sdk/importers/base.rs", "import", "path"),
    ("src/compat/python/sdk/definitions/xcom_arg.rs", "import", "module"),
    ("src/compat/python/sdk/definitions/mappedoperator.rs", "sym", "module"),
    ("src/compat/python/sdk/definitions/mappedoperator.rs", "import", "module"),
    DAG_CONFIG_IMPORT,
    ("src/compat/python/sdk/definitions/dag.rs", "import", "module"),
    ("src/compat/python/sdk/execution_time/context.rs", "import", "module"),
    ("src/compat/python/sdk/bases/decorator.rs", "import", "module"),
    (
        "src/compat/python/api_fastapi/auth/managers/base_auth_manager.rs",
        "import",
        "module",
    ),
}


def rust_imports(path, tokens, constants, errors):
    dynamic_counts = Counter()
    for i, token in enumerate(tokens):
        if i + 1 >= len(tokens) or tokens[i + 1] != "(":
            continue
        if token == "call_method1" and tokens[i - 1] == ".":
            args = list(arguments(tokens, i + 2))
            if (
                len(args) == 2
                and len(args[0]) == 1
                and args[0][0] in RUST_IMPORT_METHODS
                and args[1][:1] == ["("]
            ):
                target = next(arguments(args[1], 1), [])
                value = string_literal(target[0]) if len(target) == 1 else None
                if value is not None:
                    yield value
                else:
                    key = (path.as_posix(), args[0][0], " ".join(target))
                    dynamic_counts[key] += 1
                    if key in DYNAMIC_RUST_IMPORTS and dynamic_counts[key] == 1:
                        continue
                    errors.add(f"{path}: unresolved Python import: {' '.join(target)}")
            continue
        if token in {"import", "import_bound"} and tokens[i - 1] in {".", "::"}:
            index = int(tokens[i - 1] == "::")
        elif token in RUST_IMPORT_HELPERS and tokens[i - 1] not in {".", "fn"}:
            index = 1
        else:
            continue
        args = list(arguments(tokens, i + 2))
        if len(args) <= index or not args[index]:
            continue
        target = args[index]
        if len(target) == 1:
            value = string_literal(target[0])
            if value is not None:
                yield value
                continue
        if constants.get(target[-1]) and all(
            token == "::" or token.isidentifier() for token in target
        ):
            yield from constants[target[-1]]
            continue
        # A local literal binding, e.g. let path = "airflow.sdk", or a
        # formatted path with a static root. Strip borrowed identifier syntax.
        name = target[-1]
        resolved = False
        for j in range(i - 1, 0, -1):
            if tokens[j] == "fn":
                break
            if tokens[j - 1] == "let" and tokens[j : j + 2] == [name, "="]:
                value = string_literal(tokens[j + 2])
                if value is not None:
                    yield value
                    resolved = True
                elif tokens[j + 2 : j + 5] == ["format", "!", "("]:
                    value = string_literal(tokens[j + 5])
                    if value and "." in value:
                        prefix = value.split("{", 1)[0].rstrip(".")
                        if MODULE_NAME.fullmatch(prefix):
                            yield prefix
                            resolved = True
                break
        if resolved:
            continue
        # Literal module arrays, e.g. for name in ["attrs", "structlog"].
        if len(target) == 1:
            for j in range(i - 1, 0, -1):
                if tokens[j] == "fn":
                    break
                if tokens[j - 1 : j + 2] != ["for", name, "in"]:
                    continue
                collection = tokens[j + 2]
                if collection == "[":
                    for item in tokens[j + 3 : tokens.index("]", j + 3)]:
                        value = string_literal(item)
                        if value is not None:
                            yield value
                    resolved = True
                elif collection in constants:
                    yield from constants[collection]
                    resolved = True
                break
        if resolved:
            continue
        expression = " ".join(target)
        key = (path.as_posix(), token, expression)
        dynamic_counts[key] += 1
        limit = 2 if key == DAG_CONFIG_IMPORT else 1
        if key not in DYNAMIC_RUST_IMPORTS or dynamic_counts[key] > limit:
            errors.add(f"{path}: unresolved Python import: {expression}")


DYNAMIC_PYTHON_IMPORTS = {
    ("python/riir_airflow/_bootstrap.py", "parent_name"),
    ("python/riir_airflow/_bootstrap.py", "path"),
}


def python_imports(path, source, errors):
    tree = ast.parse(source, filename=str(path))
    module_importers = {"__import__", "import_module"}
    dynamic_counts = Counter()
    for node in ast.walk(tree):
        if isinstance(node, ast.ImportFrom):
            if node.level == 0 and node.module:
                yield node.module
                if node.module == "importlib":
                    module_importers.update(
                        alias.asname or alias.name
                        for alias in node.names
                        if alias.name == "import_module"
                    )
        elif isinstance(node, ast.Import):
            yield from (alias.name for alias in node.names)
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call):
            continue
        name = getattr(node.func, "id", None) or getattr(node.func, "attr", None)
        if name not in module_importers:
            continue
        target = (
            node.args[0]
            if node.args
            else next((kw.value for kw in node.keywords if kw.arg == "name"), None)
        )
        if target is None:
            errors.add(f"{path}: unresolved Python import")
        elif isinstance(target, ast.Constant):
            value = target.value
            if isinstance(value, str) and not value.startswith("."):
                yield value
        else:
            expression = ast.unparse(target)
            key = (path.as_posix(), expression)
            dynamic_counts[key] += 1
            if key not in DYNAMIC_PYTHON_IMPORTS or dynamic_counts[key] > 1:
                errors.add(f"{path}: unresolved Python import: {expression}")


def runtime_imports(files, errors):
    sources = {}
    for path, source in files:
        if path.suffix == ".py":
            for module in python_imports(path, source, errors):
                yield path, module
        elif path.suffix == ".rs":
            sources[path] = rust_tokens(source)

    constants = defaultdict(set)
    for tokens in sources.values():
        for name, values in rust_constants(tokens).items():
            constants[name].update(values)
    # Follow aliases such as const ASSET: &str = module::MODULE_PATH.
    for tokens in sources.values():
        for i in range(len(tokens) - 6):
            if tokens[i] != "const" or tokens[i + 2 : i + 6] != [":", "&", "str", "="]:
                continue
            end = tokens.index(";", i + 6)
            target = tokens[i + 6 : end]
            if target and all(part == "::" or part.isidentifier() for part in target):
                constants[tokens[i + 1]].update(constants.get(target[-1], ()))
    for path, tokens in sources.items():
        for module in rust_imports(path, tokens, constants, errors):
            yield path, module


def main():
    root = Path.cwd()
    with (root / "mise/python-dependencies.toml").open("rb") as file:
        packages = tomllib.load(file)["packages"]
    by_import = {
        module: distribution
        for distribution, modules in packages.items()
        for module in modules
    }
    used = set()
    errors = set()

    with (root / "pyproject.toml").open("rb") as file:
        project = tomllib.load(file)["project"]
    if {"dependencies", "optional-dependencies"} & set(project.get("dynamic", [])):
        errors.add("pyproject.toml: dynamic Python dependencies are not allowed")
    requirements = list(project.get("dependencies", []))
    for extra in project.get("optional-dependencies", {}).values():
        requirements.extend(extra)
    for requirement in requirements:
        match = REQUIREMENT_NAME.match(requirement.strip())
        if not match:
            errors.add(f"pyproject.toml: Invalid requirement: {requirement}")
            continue
        name = normalize(match.group())
        if name not in packages:
            errors.add(f"pyproject.toml: unapproved Python dependency: {name}")
        else:
            used.add(name)

    def check(path, module):
        name = module.split(".", 1)[0]
        if name in sys.stdlib_module_names or name == "riir_airflow":
            return
        if name in by_import:
            used.add(by_import[name])
        else:
            errors.add(f"{path}: unapproved Python import: {module}")

    files = (
        (path, path.read_text())
        for root_dir, pattern in (("python", "*.py"), ("src", "*.rs"))
        for path in sorted(Path(root_dir).rglob(pattern))
    )
    for path, module in runtime_imports(files, errors):
        check(path, module)

    for package in packages.keys() - used:
        errors.add(f"mise/python-dependencies.toml: unused dependency: {package}")
    if errors:
        print("\n".join(sorted(errors)), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
