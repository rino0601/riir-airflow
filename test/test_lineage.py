import os
import subprocess
import sys
from textwrap import dedent

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir"])
@pytest.mark.parametrize("reader_enabled", [False, True])
def test_hook_lineage(tmp_path, mode, reader_enabled):
    plugins = tmp_path / "plugins"
    plugins.mkdir()
    if reader_enabled:
        (plugins / "lineage_reader.py").write_text(
            dedent("""
                from airflow.sdk.lineage import HookLineageReader
                from airflow.sdk.plugins_manager import AirflowPlugin

                class FileLineageReader(HookLineageReader):
                    pass

                class LineagePlugin(AirflowPlugin):
                    name = "test_file_lineage"
                    hook_lineage_readers = [FileLineageReader]
            """)
        )

    result = subprocess.run(
        [
            sys.executable,
            "-c",
            dedent("""
                import importlib
                import inspect
                import pickle
                import sys
                import warnings
                from pathlib import Path

                mode, reader_enabled = sys.argv[1:]
                if mode != "airflow":
                    from riir_airflow import _bootstrap

                    _bootstrap.activate()

                from airflow.providers.common.compat import sdk as provider
                from airflow.providers.common.compat.lineage.hook import (
                    get_hook_lineage_collector as provider_collector,
                )
                from airflow.providers.common.sql.hooks.lineage import send_sql_hook_lineage
                from airflow.sdk import Asset, ObjectStoragePath, lineage, plugins_manager
                from airflow.sdk.lineage import HookLineage, get_hook_lineage_collector

                import airflow.lineage as legacy
                from airflow.utils.deprecation_tools import DeprecatedImportWarning

                hook_module = importlib.import_module("airflow.lineage.hook")
                with warnings.catch_warnings(record=True) as caught:
                    warnings.simplefilter("always", DeprecatedImportWarning)
                    assert legacy.hook is lineage
                    from airflow.lineage.hook import (
                        HookLineage as legacy_type,
                        HookLineageReader as legacy_reader,
                        get_hook_lineage_collector as legacy_collector,
                    )
                assert len(caught) == 4
                assert all(item.category is DeprecatedImportWarning for item in caught)
                assert all("airflow.lineage.hook" in str(item.message) for item in caught)
                assert legacy_type is HookLineage
                assert legacy_reader is lineage.HookLineageReader
                assert legacy_collector is get_hook_lineage_collector
                assert not hasattr(hook_module, "__unknown__")

                assert provider.HookLineage is HookLineage is lineage.HookLineage
                assert provider.HookLineageReader is lineage.HookLineageReader
                assert provider.get_hook_lineage_collector is get_hook_lineage_collector
                collector = get_hook_lineage_collector()
                assert provider_collector() is collector

                Path("source.txt").write_text("lineage")
                source = ObjectStoragePath(Path("source.txt").resolve().as_uri())
                destination = ObjectStoragePath(Path("destination.txt").resolve().as_uri())
                source.copy(destination)
                assert Path("destination.txt").read_text() == "lineage"
                send_sql_hook_lineage(context=source, sql="SELECT 1", row_count=1)
                if reader_enabled == "True":
                    (reader_type,) = plugins_manager.get_hook_lineage_readers_plugins()
                    assert issubclass(reader_type, lineage.HookLineageReader)
                    reader = reader_type()
                    snapshot = reader.retrieve_hook_lineage()
                    assert snapshot.inputs[0].asset.uri == str(source)
                    assert snapshot.inputs[0].context is source
                    assert snapshot.outputs[0].asset.uri == str(destination)
                    assert snapshot.outputs[0].context is destination
                    assert snapshot.extra == [
                        lineage.ExtraLineageInfo(
                            "sql_job", {"sql": "SELECT 1", "row_count": 1}, 1, source
                        )
                    ]
                else:
                    assert isinstance(collector, lineage.NoOpCollector)
                    collector.add_extra(object(), "ignored", "value")
                    assert not collector.has_collected
                    assert collector.collected_assets == HookLineage()

                collector = lineage.HookLineageCollector()
                assert not collector.has_collected
                assert collector.create_asset() is None
                assert collector.create_asset(scheme="unknown") is None
                assert collector.create_asset(scheme="file", asset_kwargs={"unknown": 1}) is None
                assert collector.create_asset(
                    scheme="file", asset_kwargs={"path": "/tmp/data", "extra": {"x": 1}}
                ) is None
                factory_asset = collector.create_asset(
                    scheme="file", asset_kwargs={"path": "/tmp/data"}, asset_extra={"x": 1}
                )
                assert isinstance(factory_asset, Asset)
                assert factory_asset.uri == "file:///tmp/data"
                assert factory_asset.extra == {"x": 1}
                named = collector.create_asset(scheme="unknown", name="data", group="example")
                assert (named.name, named.group) == ("data", "example")

                class CustomCollector(lineage.HookLineageCollector):
                    def create_asset(self, **kwargs):
                        if kwargs["scheme"] == "custom":
                            return Asset(uri="file:///custom", extra=kwargs["asset_extra"])
                        return super().create_asset(**kwargs)

                collector = CustomCollector()
                context, other = [], []
                asset_extra = {"a": 1, "b": 2}
                collector.add_input_asset(context, "custom", asset_extra=asset_extra)
                collector.add_input_asset(context, "custom", asset_extra={"b": 2, "a": 1})
                collector.add_input_asset(other, "custom", asset_extra=asset_extra)
                collector.add_input_asset(context, "custom", asset_extra={"a": 3})
                collector.add_input_asset(context, uri="file:///ignored")
                collector.add_input_asset(context, "custom", asset_extra=asset_extra)
                collector.add_output_asset(context, "custom", asset_extra=asset_extra)

                class StringValue:
                    def __str__(self):
                        return "metadata"

                metadata = {"value": StringValue(), "count": 1}
                collector.add_extra(context, "", "ignored")
                collector.add_extra(context, "query", 0)
                collector.add_extra(context, "query", metadata)
                collector.add_extra(context, "query", {"count": 1, "value": "metadata"})
                collector.add_extra(other, "query", metadata)
                collector.add_extra(context, "ignored", "over capacity")

                assert collector.has_collected
                snapshot = collector.collected_assets
                assert type(snapshot) is HookLineage
                assert [row.count for row in snapshot.inputs] == [2, 1, 1]
                assert [row.asset.extra for row in snapshot.inputs] == [
                    asset_extra, asset_extra, {"a": 3}
                ]
                assert snapshot.inputs[0].context is context
                assert snapshot.inputs[1].context is other
                assert snapshot.outputs == [
                    lineage.AssetLineageInfo(Asset(uri="file:///custom", extra=asset_extra), 1, context)
                ]
                assert snapshot.extra == [
                    lineage.ExtraLineageInfo("query", metadata, 2, context),
                    lineage.ExtraLineageInfo("query", metadata, 1, other),
                ]
                assert snapshot.extra[0].value is metadata
                assert snapshot.extra[1].context is other
                snapshot.inputs.clear()
                assert len(collector.collected_assets.inputs) == 3
                assert HookLineage().inputs is not HookLineage().inputs
                assert pickle.loads(pickle.dumps(HookLineage())) == HookLineage()
                if mode != "airflow":
                    class FactoryOptions(dict):
                        def keys(self):
                            raise AssertionError("unexpected override of dict keyword expansion")

                    from_dict_subclass = collector.create_asset(
                        scheme="file", asset_kwargs=FactoryOptions(path="/tmp/data")
                    )
                    assert from_dict_subclass.uri == "file:///tmp/data"

                    create_asset = inspect.signature(lineage.HookLineageCollector.create_asset)
                    assert str(create_asset) == (
                        "(self, *, scheme: 'str | None' = None, uri: 'str | None' = None, "
                        "name: 'str | None' = None, group: 'str | None' = None, "
                        "asset_kwargs: 'dict | None' = None, "
                        "asset_extra: 'dict[str, JsonValue] | None' = None) -> 'Asset | None'"
                    )
                    signature = inspect.signature(collector.add_output_asset)
                    assert list(signature.parameters) == [
                        "context", "scheme", "uri", "name", "group", "asset_kwargs", "asset_extra"
                    ]
                    assert signature.parameters["scheme"].kind == (
                        inspect.Parameter.POSITIONAL_OR_KEYWORD
                    )
                    assert str(inspect.signature(lineage.HookLineageReader)) == "(**kwargs)"
                    noop = lineage.NoOpCollector()
                    assert str(inspect.signature(noop.add_extra)) == "(*_, **__)"
                    noop.add_extra("anything", unexpected="value", _collector="keyword")
                    assert not noop.has_collected
                    assert noop.collected_assets == HookLineage()

                    cached = get_hook_lineage_collector()
                    get_hook_lineage_collector.cache_clear()
                    replacement = get_hook_lineage_collector()
                    assert type(replacement) is type(cached)
                    assert replacement is not cached
                    assert get_hook_lineage_collector() is replacement
            """),
            mode,
            str(reader_enabled),
        ],
        cwd=tmp_path,
        env={
            **os.environ,
            "AIRFLOW__CORE__PLUGINS_FOLDER": str(plugins),
            "AIRFLOW__CORE__LOAD_EXAMPLES": "false",
            "AIRFLOW__LINEAGE__MAX_ASSETS_PER_COLLECTOR": "3",
            "AIRFLOW__LINEAGE__MAX_EXTRAS_PER_COLLECTOR": "2",
        },
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


def test_hook_redirects_without_airflow(compat_runtime):
    python, _, env = compat_runtime
    subprocess.run(
        [
            python,
            "-I",
            "-c",
            """
import warnings
from riir_airflow._bootstrap import activate

activate()
from airflow import DeprecatedImportWarning
from airflow.hooks import base
from airflow import lineage
from airflow.sdk import BaseHook, lineage as sdk

with warnings.catch_warnings(record=True) as caught:
    warnings.simplefilter("always")
    from airflow.hooks.base import BaseHook as LegacyHook
    assert lineage.hook is sdk
    from airflow.lineage.hook import HookLineage
    assert not hasattr(base, "unknown")
    assert not hasattr(lineage, "unknown")

assert [w.category for w in caught] == [DeprecatedImportWarning] * 3
assert LegacyHook is BaseHook and HookLineage is sdk.HookLineage
assert LegacyHook(logger_name="probe").log.name == "airflow.task.hooks.probe"
""",
        ],
        env=env,
        check=True,
        timeout=30,
    )
