import os
import subprocess
import sys
from textwrap import dedent

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir"])
def test_asset_declaration_and_schedule(tmp_path, mode):
    (tmp_path / "asset_provider.py").write_text(
        dedent(
            """
            def normalize(parts):
                if not parts.path.startswith("/canonical"):
                    return parts._replace(path="/canonical" + parts.path)
                return parts

            def get_provider_info():
                return {
                    "package-name": "asset-provider",
                    "name": "Asset test provider",
                    "description": "Provides a URI normalizer",
                    "versions": ["1.0"],
                    "asset-uris": [
                        {"schemes": ["example"], "handler": "asset_provider.normalize"}
                    ],
                }
            """
        )
    )
    provider = tmp_path / "asset_provider-1.0.dist-info"
    provider.mkdir()
    (provider / "METADATA").write_text("Name: asset-provider\nVersion: 1.0\n")
    (provider / "entry_points.txt").write_text(
        "[apache_airflow_provider]\nprovider_info = asset_provider:get_provider_info\n"
    )
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            dedent(
                """
                import inspect
                import os
                import pickle
                import sys

                import attrs
                import pytest

                mode = sys.argv[1]

                if mode != "airflow":
                    from riir_airflow import _bootstrap

                    _bootstrap.activate()

                from airflow.providers.common.compat.assets import Asset as ProviderAsset
                from airflow.exceptions import AirflowTimetableInvalid
                from airflow.sdk import (
                    DAG, Asset, AssetAccessControl, AssetAlias, AssetAll, AssetAny, AssetTriggeredTimetable,
                    AssetWatcher, Metadata, asset, task,
                )
                from airflow.sdk.definitions.asset import Asset as ModuleAsset
                from airflow.sdk.definitions.asset import AssetNameRef, AssetUriRef, Dataset, Model
                from airflow.sdk.definitions.asset.decorators import asset as package_decorator
                from airflow.sdk.definitions.asset.metadata import Metadata as PackageMetadata
                from airflow.serialization.serialized_objects import DagSerialization
                from airflow.triggers.base import BaseEventTrigger, TriggerEvent

                assert Asset is ProviderAsset is ModuleAsset
                assert asset is package_decorator
                assert Metadata is PackageMetadata
                assert tuple(inspect.signature(Asset).parameters) == (
                    "name", "uri", "group", "extra", "watchers", "access_control",
                )
                assert tuple(inspect.signature(Asset.ref).parameters) == ("name", "uri")

                with pytest.warns(UserWarning, match="should not contain a password") as warnings:
                    source = Asset("source", "FILE://user:secret@host/data///?z=2&a=1#ignore")
                if mode == "riir":
                    assert warnings[0].filename == "<string>"
                assert os.fspath(source) == "file://host/data?a=1&z=2"
                assert source.normalized_uri == source.uri
                assert Asset(uri="x-custom://host/path/#keep").uri == "x-custom://host/path/#keep"
                assert Asset("opaque").normalized_uri is None
                external = Asset(uri="example://host/data/#ignore")
                assert external.uri == external.normalized_uri == "example://host/canonical/data"
                assert Asset("source", extra=None).extra == {}
                assert Dataset("source").group == "dataset"
                assert Model("source").group == "model"
                assert Asset.ref(name="source") == AssetNameRef("source")
                assert Asset.ref(uri=source.uri) == AssetUriRef(source.uri)

                with pytest.raises(TypeError, match="requires either"):
                    Asset()
                with pytest.raises(TypeError, match="either name or URI"):
                    Asset.ref(name="source", uri=source.uri)
                with pytest.raises(ValueError, match="reserved"):
                    Asset(uri="airflow://source")
                with pytest.raises(ValueError, match="prohibited name"):
                    Asset("context")
                with pytest.raises(ValueError, match="cannot exceed"):
                    AssetAlias("a" * 1501)
                with pytest.raises(ValueError, match="whitespace"):
                    Asset("source", group="  ")
                with pytest.raises(ValueError, match="must inherit BaseEventTrigger"):
                    AssetWatcher("watch", object())

                @attrs.define(eq=False)
                class ProviderAssetExtension(Asset):
                    label: str = "provider"

                # attrs extensions inherit Airflow's equality over base fields.
                extension = ProviderAssetExtension(name=source.name, uri=source.uri)
                assert extension == source and hash(extension) == hash(source)
                assert pickle.loads(pickle.dumps(source)) == source

                class WatchTrigger(BaseEventTrigger):
                    def serialize(self):
                        return "__main__.WatchTrigger", {}

                    async def run(self):
                        yield TriggerEvent("asset ready")

                watched = Asset(
                    "watched",
                    watchers=[AssetWatcher("test", WatchTrigger())],
                    access_control=AssetAccessControl(producer_teams=["analytics"]),
                )
                alias = AssetAlias("source-alias")
                ref = Asset.ref(uri=source.uri)
                union = source | alias | ref
                assert union == AssetAny(source, alias, ref)
                assert union.requires_batching is False
                schedule = union & watched
                assert schedule == AssetAll(union, watched)
                assert schedule.requires_batching is True
                with pytest.raises(AirflowTimetableInvalid, match="require batch_asset_events"):
                    AssetTriggeredTimetable(schedule, batch_asset_events=False).validate()

                @asset(schedule=None)
                def produced():
                    return None

                assert isinstance(produced, Asset)

                with DAG("asset_consumer", schedule=schedule, max_active_runs=1) as consumer:
                    @task(outlets=[produced])
                    def transformed():
                        return None
                    transformed()

                serialized = DagSerialization.deserialize_dag(
                    DagSerialization.serialize_dag(consumer)
                )
                assert serialized.timetable.batch_asset_events is True
                restored = serialized.timetable.asset_condition
                assert restored.requires_batching is True
                alternatives, restored_watch = restored.objects
                restored_source, restored_alias, restored_ref = alternatives.objects
                assert (restored_source.name, restored_source.uri) == (source.name, source.uri)
                assert restored_alias.name == alias.name
                assert restored_ref.uri == ref.uri
                assert restored_watch.watchers[0].name == "test"
                assert restored_watch.access_control["producer_teams"] == ["analytics"]
                assert serialized.task_ids == ["transformed"]
                """
            ),
            mode,
        ],
        cwd=tmp_path,
        env={
            **os.environ,
            "AIRFLOW_HOME": str(tmp_path),
            "AIRFLOW__CORE__PLUGINS_FOLDER": str(tmp_path / "plugins"),
        },
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


def test_asset_access_control_without_airflow(tmp_path):
    from importlib.util import find_spec
    from pathlib import Path

    for name in (
        "riir_airflow",
        "attr",
        "attrs",
        "dateutil",
        "jinja2",
        "markupsafe",
        "pendulum",
        "pluggy",
        "six",
        "wrapt",
    ):
        spec = find_spec(name)
        source = Path(spec.origin)
        if spec.submodule_search_locations is not None:
            source = source.parent
        (tmp_path / source.name).symlink_to(source)

    subprocess.run(
        [
            sys.executable,
            "-S",
            "-c",
            dedent("""
                from riir_airflow import _bootstrap

                _bootstrap.activate()
                from airflow.sdk import DAG
                assert DAG("example", schedule=None).timetable.can_be_scheduled is False
                assert DAG("once", schedule="@once").timetable.can_be_scheduled is True
                assert DAG("continuous", schedule="@continuous", max_active_runs=1).timetable.active_runs_limit == 1

                from airflow.sdk import Asset, AssetAccessControl
                from airflow.sdk.definitions.asset import AssetAccessControl as Control

                assert Control is AssetAccessControl
                first = Asset("first").access_control
                assert first == Control([], None, True)
                first.producer_teams.append("analytics")
                assert Asset("second").access_control.producer_teams == []
                policy = Control(["analytics"], ["finance"], False)
                assert Asset("custom", access_control=policy).access_control is policy
                for field in ("producer_teams", "consumer_teams"):
                    for entry in ("", "  ", 1):
                        try:
                            Control(**{field: [entry]})
                        except ValueError as error:
                            assert field in str(error)
                        else:
                            raise AssertionError(field)
                try:
                    policy.allow_global = 1
                except TypeError:
                    assert policy.allow_global is False
                else:
                    raise AssertionError("allow_global")
            """),
        ],
        cwd=tmp_path,
        env={**os.environ, "PYTHONPATH": "", "AIRFLOW_HOME": str(tmp_path)},
        check=True,
        timeout=60,
    )
