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
        self.write("mise/pyo3-outside-compat.toml", "[calls]\n")
        self.write("src/runtime.rs", "")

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

    def allow_import(self):
        self.write(
            "mise/pyo3-outside-compat.toml",
            """[calls]
"src/runtime.rs" = ['py . import ( "json" )']
""",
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

    def test_existing_allowance_ignores_formatting_and_comments(self):
        self.allow_import()
        self.write(
            "src/runtime.rs",
            """fn run() {
                py /* receiver */ . import(
                    "json", // optional comma
                );
                // py.import("attr");
                let doc = r#"py.import("attr")?.call0()"#;
            }""",
        )
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_new_call_spellings_and_references_are_rejected(self):
        for source in (
            'py.import("json");',
            'PyModule::import(py, "json");',
            'loader.call_method1("import_module", ("json",));',
            "object.call((), None);",
            "object.call0();",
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
                self.assertIn(
                    "unapproved Python call outside src/compat", result.stderr
                )

    def test_same_call_count_cannot_replace_an_allowance(self):
        self.allow_import()
        for source in ('py.import("hashlib");', 'another.import("json");'):
            with self.subTest(source=source):
                self.write("src/runtime.rs", f"fn run() {{ {source} }}")
                result = self.check()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("unapproved Python call", result.stderr)
                self.assertIn("unused Python call allowance", result.stderr)

    def test_chained_call_arguments_are_part_of_allowance(self):
        self.write(
            "mise/pyo3-outside-compat.toml",
            """[calls]
"src/runtime.rs" = [
    'py . import ( "json" )',
    'py . import ( "json" ) ? . call_method1 ( "loads" , ( value , ) )',
]
""",
        )
        self.write(
            "src/runtime.rs",
            'fn run() { py.import("json")?.call_method1("loads", (value,),); }',
        )
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)
        for call in ('"dumps", (value,)', '"loads", (other,)', '"loads", (value)'):
            with self.subTest(call=call):
                self.write(
                    "src/runtime.rs",
                    f'fn run() {{ py.import("json")?.call_method1({call}); }}',
                )
                result = self.check()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("unapproved Python call", result.stderr)
                self.assertIn("unused Python call allowance", result.stderr)

    def test_duplicate_and_stale_allowances_are_rejected(self):
        self.allow_import()
        self.write("src/runtime.rs", 'fn run() { py.import("json"); }')
        self.assertEqual(self.check().returncode, 0)
        self.write(
            "src/runtime.rs", 'fn run() { py.import("json"); py.import("json"); }'
        )
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unapproved Python call", result.stderr)
        self.write("src/runtime.rs", "")
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unused Python call allowance", result.stderr)
        self.write("mise/pyo3-outside-compat.toml", "[calls]\n")
        self.assertEqual(self.check().returncode, 0)

    def test_allowance_is_specific_to_source_path(self):
        self.allow_import()
        self.write("src/other.rs", 'fn run() { py.import("json"); }')
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("src/other.rs: unapproved", result.stderr)
        self.assertIn("src/runtime.rs: unused", result.stderr)
