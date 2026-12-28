import os
import py_compile
import sys
from importlib import import_module
from pathlib import Path
from types import SimpleNamespace
from zipfile import ZipFile

import pytest

os.environ["DAG_TEST_NATIVE"] = str(sys.argv[1] == "riir")
if sys.argv[1] == "riir":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

from airflow.sdk import importers
from airflow.sdk.exceptions import AirflowConfigException
from airflow.sdk.importers import base, python_importer, zip_importer

assert import_module("airflow.sdk.importers") is importers
for child in (base, python_importer, zip_importer):
    assert import_module(child.__name__) is child
exports = {
    "AbstractDagImporter": base,
    "DagDefinition": base,
    "DagImportError": base,
    "DagImportResult": base,
    "DagImportWarning": base,
    "DagImporterRegistry": base,
    "DagSourceCode": base,
    "FileDagDefinition": base,
    "FilesystemDagDefinition": base,
    "PythonDagImporter": python_importer,
    "ZipImporter": zip_importer,
    "ZipMemberDagDefinition": zip_importer,
    "find_file_dag_definitions": base,
    "get_file_suffix": base,
    "get_importer_registry": base,
    "reset_importer_registry": base,
}
assert importers.__all__ == list(exports)
for name, child in exports.items():
    assert getattr(importers, name) is getattr(child, name)
with pytest.raises(TypeError):
    importers.AbstractDagImporter()

root = Path(os.environ["AIRFLOW_HOME"]) / "sources"
root.mkdir()
bundle = SimpleNamespace(path=root, name="example")
source = Path(__file__).with_name("dags") / "asset_decorator_probe.py"
plain = root / "example.py"
plain.write_bytes(source.read_bytes())
py_compile.compile(str(plain), cfile=str(root / "example.pyc"), doraise=True)
archive = root / "bundle.zip"
with ZipFile(archive, "w") as z:
    z.write(plain, "nested/example.py")
    z.write(root / "example.pyc", "nested/example.pyc")
    z.write(root / "example.pyc", "compiled.pyc")
    z.write(plain, "../escape.py")
    z.writestr("zip_helper.py", b"message = 'broken'")
    z.writestr(
        "nested/broken.py",
        b"# airflow DAG\nimport warnings, zip_helper\nwarnings.warn('notice')\n"
        b"raise ValueError(zip_helper.message)",
    )
(root / "bad.zip").write_bytes(b"invalid")

registry = importers.get_importer_registry()
assert registry is importers.get_importer_registry()
assert isinstance(registry.get_importer("DAG.PY"), importers.PythonDagImporter)
assert isinstance(
    registry.get_importer(root / "example.pyc"), importers.PythonDagImporter
)
assert isinstance(registry.get_importer(archive), importers.ZipImporter)
seen = set()
for loader, item in registry.list_dag_definitions(bundle):
    if isinstance(item, importers.DagImportError):
        assert item.error_type == "zip_read_error"
        assert item.source_reference == "bad.zip"
        seen.add(item.source_reference)
        continue
    loc = item.get_relative_loc(root)
    assert loc not in seen
    seen.add(loc)
    assert isinstance(loader, importers.ZipImporter) == loc.startswith("bundle.zip/")
    result = loader.import_definition(item, bundle)
    assert str(archive) not in sys.path
    if loc.endswith("broken.py"):
        assert not result.success and not result.dags
        (warning,) = result.warnings
        assert warning.warning_type == "UserWarning" and warning.message == "notice"
        (error,) = result.errors
        assert error.format_message() == f"Error in {item!r} [import]: broken"
        assert "ValueError: broken" in error.stacktrace
        continue
    assert result.success, result.errors
    assert {d.dag_id for d in result.dags} == {"produce", "publish", "stacked"}
    assert all(d.relative_fileloc == loc for d in result.dags)
    code = loader.get_source_code(item)
    assert code.language == "python"
    if loc.endswith(".py"):
        assert code.source_code == plain.read_text()
assert seen == {
    "example.py",
    "bundle.zip/nested/example.py",
    "bundle.zip/compiled.pyc",
    "bundle.zip/nested/broken.py",
    "bad.zip",
}


class Custom(importers.AbstractDagImporter[importers.FileDagDefinition]):
    supported_extensions = ["PY"]

    def can_handle(self, definition):
        return False

    def list_dag_definitions(self, bundle, *, safe_mode=True):
        yield importers.FilesystemDagDefinition(bundle.path / "example.py")

    def import_definition(self, definition, bundle):
        return importers.DagImportResult(definition)

    def get_source_code(self, definition, dag_id=None):
        return importers.DagSourceCode("custom", "text")


custom = Custom()
registry.register(custom)
assert registry.get_importer(plain) is custom
assert [
    i for i, d in registry.list_dag_definitions(bundle) if repr(d) == str(plain)
] == [custom]
registry.register_specs(
    [{"classpath": "missing.Loader", "extensions": ["foo"]}], context="test"
)
assert registry.can_handle("example.foo")
with pytest.raises(AirflowConfigException, match="missing.Loader"):
    registry.get_importer("example.foo")


for path, detail in (
    ("Invalid", "Invalid doesn't look like a module path"),
    (
        "airflow.sdk.NoImporter",
        'Module "airflow.sdk" does not define a "NoImporter" attribute/class',
    ),
):
    invalid = importers.DagImporterRegistry()
    invalid.register_specs([{"classpath": path, "extensions": ["foo"]}], context="test")
    with pytest.raises(AirflowConfigException) as failure:
        invalid.get_importer("example.foo")
    assert isinstance(failure.value.__cause__, ImportError)
    assert str(failure.value.__cause__) == detail


class Fallback(Custom):
    supported_extensions = []

    def can_handle(self, definition):
        return True


registry.register(Fallback())
last = Fallback()
registry.register(last)
assert registry.get_importer("example.unknown") is last
assert registry.get_importer(plain) is custom
importers.reset_importer_registry()
assert importers.get_importer_registry() is not registry
