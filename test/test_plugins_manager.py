import os
import subprocess
import sys
from importlib.metadata import distribution
from textwrap import dedent

import pytest


@pytest.mark.parametrize("native", [False, True], ids=["airflow", "riir"])
@pytest.mark.parametrize("eager", [False, True], ids=["lazy", "eager"])
def test_plugin_discovery_and_extensions(tmp_path, native, eager):
    plugins = tmp_path / "plugins"
    plugins.mkdir()
    (plugins / "directory_plugin.py").write_text(
        dedent("""
        from airflow.listeners import hookimpl
        from airflow.partition_mappers.temporal import StartOfDayMapper
        from airflow.timetables.simple import NullTimetable
        from airflow.plugins_manager import AirflowPlugin
        from airflow.sdk import BaseOperatorLink
        from airflow.sdk.bases.timetable import BaseTimetable
        from fastapi import FastAPI

        def greet():
            return "hello"

        class Link(BaseOperatorLink):
            name = "Plugin link"

            def get_link(self, operator, *, ti_key):
                return "https://example.com/"

        class Listener:
            called = False

            @hookimpl
            def on_starting(self, component):
                self.called = component == "plugin probe"

        class Schedule(BaseTimetable):
            pass

        class DirectoryPlugin(AirflowPlugin):
            name = "directory_plugin"
            team_name = "example"
            calls = 0
            macros = [greet]
            listeners = [Listener()]
            global_operator_extra_links = [Link()]
            timetables = [Schedule, NullTimetable]
            partition_mappers = [StartOfDayMapper]
            fastapi_apps = [{"app": FastAPI(), "url_prefix": "/ext", "name": "extension"}]
            external_views = [
                {"name": "Scoped", "href": "/hello", "destination": "dag",
                 "applies_to": {"dag.dag_id": ("example",), "owners": None}},
                {"name": "Typo", "href": "/bad", "destination": "dag",
                 "applies_to": {"dag.dga_id": ["example"]}},
            ]
            ui_actions = [
                {"name": "Inspect", "action_type": "link", "destination": "dag",
                 "href": "/hello"},
                {"name": "Broken", "action_type": "link", "destination": ["dag"]},
            ]
            ui_translations = [
                {"en": {"common": {"section": {"first": "one"}}}},
                {"en": {"common": {"section": {"second": "two"}}}},
            ]

            @classmethod
            def on_load(cls):
                cls.calls += 1
        """)
    )
    (plugins / "ignored.py").write_text(
        "raise AssertionError('ignored plugin loaded')\n"
    )
    (plugins / ".airflowignore").write_text("ignored.py\n")
    (plugins / "broken.py").write_text(
        dedent("""
        from airflow.plugins_manager import AirflowPlugin

        class Broken(AirflowPlugin):
            name = "broken"

            @classmethod
            def on_load(cls):
                raise RuntimeError("broken on_load")
        """)
    )
    (tmp_path / "provider_plugins.py").write_text(
        dedent("""
        from airflow.sdk.plugins_manager import AirflowPlugin

        class Entrypoint(AirflowPlugin):
            name = "entrypoint_plugin"

        class Duplicate(AirflowPlugin):
            name = "directory_plugin"

        class Provider(AirflowPlugin):
            name = "provider_plugin"
        """)
    )
    (tmp_path / "provider_metadata.py").write_text(
        dedent("""
        def invalid_info():
            return {**provider_info(), "package-name": "invalid-provider", "filesystems": [1]}

        def missing_name():
            info = provider_info()
            del info["package-name"]
            return info

        def provider_info():
            return {
                "package-name": "example-provider",
                "name": "Example",
                "description": "Example provider",
                "versions": ["1.0"],
                "plugins": [
                    {"name": "Example plugin", "plugin-class": "provider_plugins.Provider"}
                ],
            }
        """)
    )
    invalid = tmp_path / "invalid_provider-1.0.dist-info"
    invalid.mkdir()
    (invalid / "METADATA").write_text("Name: invalid-provider\nVersion: 1.0\n")
    (invalid / "entry_points.txt").write_text(
        "[apache_airflow_provider]\nprovider_info = provider_metadata:invalid_info\n"
    )
    dist = tmp_path / "example_provider-1.0.dist-info"
    dist.mkdir()
    (dist / "METADATA").write_text(
        "Metadata-Version: 2.1\nName: Example.-_Provider\nVersion: 1.0\n"
        "Project-URL: Home, https://example.org\n"
        "Project-URL: Documentation\n"
        "Project-URL: doCumentation  , https://example.org/docs,1\n"
        "Project-URL: Documentation, https://example.org/later\n"
    )
    (dist / "entry_points.txt").write_text(
        dedent("""
        [airflow.plugins]
        example = provider_plugins:Entrypoint
        duplicate = provider_plugins:Duplicate

        [apache_airflow_provider]
        missing_name = provider_metadata:missing_name
        provider_info = provider_metadata:provider_info
        """)
    )
    # A later installation with the same normalized name must not be loaded.
    later = tmp_path / "later"
    duplicate = later / "example_provider-2.0.dist-info"
    duplicate.mkdir(parents=True)
    (duplicate / "METADATA").write_text("Name: example_provider\nVersion: 2.0\n")
    (duplicate / "entry_points.txt").write_text(
        "[apache_airflow_provider]\nprovider_info = provider_metadata:missing\n"
    )
    activation = (
        "from riir_airflow import _bootstrap\n_bootstrap.activate()\n" if native else ""
    )
    code = dedent("""
        import sys
        import typing

        from airflow import plugins_manager as manager
        from airflow.plugins_manager import AirflowPlugin, ExternalViewDict

        assert manager is sys.modules["airflow.plugins_manager"]
        assert AirflowPlugin is manager.AirflowPlugin
        assert typing.is_typeddict(ExternalViewDict)
        native, eager = (value == "True" for value in sys.argv[1:])
        assert (AirflowPlugin.__module__ == manager.__name__) == native
        assert ("directory_plugin" in sys.modules) == eager

        class MissingName(AirflowPlugin):
            pass

        try:
            MissingName.validate()
        except Exception as error:
            assert type(error).__name__ == "AirflowPluginException"
        else:
            raise AssertionError("Missing plugin name accepted")

        manager.ensure_plugins_loaded()
        manager.ensure_plugins_loaded()
        info = {entry["name"]: entry for entry in manager.get_plugin_info()}
        own = info["directory_plugin"]
        assert {"directory_plugin", "entrypoint_plugin"} <= info.keys()
        assert ("provider_plugin" in info) == eager
        from airflow.providers_manager import ProvidersManager
        from airflow.sdk.providers_manager_runtime import ProvidersManagerTaskRuntime

        for registry in (ProvidersManager(), ProvidersManagerTaskRuntime()):
            assert "invalid-provider" not in registry.providers
            provider = registry.providers["example-provider"]
            assert provider.version == "1.0"
            assert provider.data["documentation-url"] == "https://example.org/docs,1"

        from directory_plugin import DirectoryPlugin

        assert issubclass(DirectoryPlugin, AirflowPlugin)
        assert DirectoryPlugin.calls == 1

        from airflow.listeners.listener import get_listener_manager

        get_listener_manager().hook.on_starting(component="plugin probe")
        assert DirectoryPlugin.listeners[0].called

        assert own["fastapi_apps"][0]["app"] == "fastapi.applications.FastAPI"
        assert "team_name" not in own["fastapi_apps"][0]
        assert manager.get_fastapi_plugins()[0][0]["team_name"] == "example"
        assert [view["name"] for view in own["external_views"]] == ["Scoped"]
        assert own["external_views"][0]["applies_to"] == {"dag.dag_id": ["example"]}
        assert [action["name"] for action in own["ui_actions"]] == ["Inspect"]

        link = manager.get_global_operator_extra_links()[0]
        assert link.name == "Plugin link"
        assert manager.is_extra_link_visible_to_team(link, "example")
        assert not manager.is_extra_link_visible_to_team(link, None)
        assert manager.get_timetables_plugins()["directory_plugin.Schedule"].__name__ == "Schedule"
        teams = manager.get_scheduling_class_teams()
        assert teams["directory_plugin.Schedule"] == {"example"}
        assert "airflow.timetables.simple.NullTimetable" not in teams
        assert "airflow.partition_mappers.temporal.StartOfDayMapper" not in teams

        manager.integrate_macros_plugins()
        from airflow.sdk.execution_time import macros

        assert macros.directory_plugin.greet() == "hello"
        assert manager.get_ui_translations()["en"]["common"] == {
            "section": {"first": "one", "second": "two"}
        }
        errors = manager.get_import_errors()
        assert "broken on_load" in errors.values(), errors
        assert any("already registered" in message for message in errors.values()), errors
        assert not any("ignored.py" in source for source in errors), errors
    """)
    env = os.environ | {
        "AIRFLOW_HOME": str(tmp_path),
        "AIRFLOW__CORE__LOAD_EXAMPLES": "False",
        "AIRFLOW__CORE__LAZY_LOAD_PLUGINS": str(not eager),
        "AIRFLOW__CORE__LAZY_DISCOVER_PROVIDERS": str(not eager),
        "AIRFLOW__CORE__PLUGINS_FOLDER": str(plugins),
        "AIRFLOW__CORE__MULTI_TEAM": "False",
        "AIRFLOW__CORE__DAG_IGNORE_FILE_SYNTAX": "glob",
        "PYTHONPATH": os.pathsep.join(map(str, (tmp_path, later))),
    }
    result = subprocess.run(
        [sys.executable, "-c", activation + code, str(native), str(eager)],
        env=env,
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


@pytest.mark.parametrize("native", [False, True], ids=["airflow", "riir"])
def test_provider_declared_name_must_match_normalized_distribution(tmp_path, native):
    dist = tmp_path / "sample_provider-1.0.dist-info"
    dist.mkdir()
    (dist / "METADATA").write_text("Name: Sample_Provider\nVersion: 1.0\n")
    (dist / "entry_points.txt").write_text(
        "[apache_airflow_provider]\nprovider_info = sample_provider:info\n"
    )
    (tmp_path / "sample_provider.py").write_text(
        dedent("""
        def info():
            return {
                "package-name": "sample_provider",
                "name": "Sample",
                "description": "Sample provider",
                "versions": ["1.0"],
            }
        """)
    )
    activation = (
        "from riir_airflow import _bootstrap\n_bootstrap.activate()\n" if native else ""
    )
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            activation + "from airflow.providers_manager import ProvidersManager\n"
            "ProvidersManager().providers",
        ],
        env=os.environ | {"AIRFLOW_HOME": str(tmp_path), "PYTHONPATH": str(tmp_path)},
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode != 0
    assert result.stderr.rstrip().splitlines()[-1].split(":", 1)[0] == "ValueError", (
        result.stderr
    )


def test_local_dags_and_plugins_without_core_provider_manager(tmp_path):
    package = tmp_path / "airflow"
    package.mkdir()
    # Airflow extends its package path across all site directories.
    site = distribution("apache-airflow-core").locate_file("airflow").parent
    for child in site.iterdir():
        if child.name not in ("airflow", "__pycache__"):
            (tmp_path / child.name).symlink_to(child)
    for child in (site / "airflow").iterdir():
        if child.name != "__pycache__":
            (package / child.name).symlink_to(child)
    dags = tmp_path / "dags"
    dags.mkdir()
    (dags / "probe.py").write_text(
        dedent("""
        from airflow import plugins_manager
        from airflow.configuration import AirflowConfigParser
        from airflow.sdk import DAG

        plugins_manager.ensure_plugins_loaded()
        method = AirflowConfigParser().get_from_provider_metadata_config_fallback_defaults(
            "standard", "venv_install_method"
        )
        dag = DAG(f"provider_{method}", schedule=None)
        """)
    )
    result = subprocess.run(
        [
            sys.executable,
            "-S",
            "-c",
            dedent("""
            import sys
            from importlib.util import find_spec
            from pathlib import Path
            from riir_airflow import _bootstrap
            from riir_airflow.__main__ import cli_app

            # Upstream DagBag imports the bundle manager during startup.
            _bootstrap.activate()
            import airflow.dag_processing.dagbag
            Path("airflow/providers_manager.py").unlink()
            sys.modules.pop("airflow.providers_manager")
            cli_app()
            assert find_spec("airflow.providers_manager") is None
            """),
            "dags",
            "list",
        ],
        cwd=tmp_path,
        env=os.environ
        | {
            "PYTHONPATH": str(tmp_path),
            "AIRFLOW__CORE__DAGS_FOLDER": str(dags),
            "AIRFLOW_HOME": str(tmp_path),
            "AIRFLOW__CORE__LOAD_EXAMPLES": "False",
            "AIRFLOW__CORE__LAZY_DISCOVER_PROVIDERS": "False",
            "AIRFLOW__CORE__LAZY_LOAD_PLUGINS": "True",
        },
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stderr
    assert "provider_auto" in result.stdout, result.stdout + result.stderr
