"""Black-box regressions for the PyO3 call-site policy command."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

CHECKER = Path("mise/check_pyo3_outside_compat.py").resolve()


class TestPyo3OutsideCompat(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def write(self, path, content):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content)

    def check(self):
        return subprocess.run(
            [sys.executable, str(CHECKER)],
            cwd=self.root,
            capture_output=True,
            text=True,
            timeout=30,
        )

    def test_compatibility_tree_is_exempt(self):
        self.write(
            "src/compat/python/example.rs",
            'fn run() { py.import("json")?.call_method0("loads"); }',
        )
        self.write("src/compatibility/example.rs", 'fn run() { py.import("json"); }')
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("src/compatibility/example.rs", result.stderr)
        self.assertNotIn("src/compat/python/example.rs", result.stderr)
        self.write("src/compatibility/example.rs", "")
        self.assertEqual(self.check().returncode, 0)

    def test_comments_and_literals_are_ignored(self):
        self.write(
            "src/runtime.rs",
            """fn run() {
                // py.import("attr");
                let doc = r#"py.import("attr")?.call0()"#;
            }""",
        )
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_chained_calls_are_each_rejected(self):
        self.write(
            "src/runtime.rs",
            'fn run() { py /* receiver */ . import("json",)?.call_method1("loads", (value,),); }',
        )
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("import", result.stderr)
        self.assertIn("call_method1", result.stderr)

    def test_call_spellings_and_references_are_rejected(self):
        for source in (
            'py.import("json");',
            'PyModule::import(py, "json");',
            'loader.call_method1("import_module", ("json",));',
            "object.call((), None);",
            "object.call0();",
            "object.call_method_bound(name, args, None);",
            "let method = PyAnyMethods::r#call1;",
            "object.call1((42,));",
            'object.r#call_method0("resolve");',
            'PyAnyMethods::call_method0(&object, "resolve");',
            "let import = Python::import;",
            'object.call_method1::<_, _>("resolve", (42,));',
        ):
            with self.subTest(source=source):
                self.write("src/runtime.rs", f"fn run() {{ {source} }}")
                result = self.check()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("Python call outside src/compat", result.stderr)
