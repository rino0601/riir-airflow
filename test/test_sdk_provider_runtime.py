import os
import subprocess
import sys
from importlib.metadata import distribution
from textwrap import dedent

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir"])
def test_sdk_provider_lookup(tmp_path, mode):
    # Configuration and filesystem support are still upstream. Give them
    # their normal startup environment, then remove the registry before
    # activating RIIR. Only the temporary package tree is modified.
    sdk = distribution("apache-airflow-task-sdk")
    for folder in ("airflow", "airflow/sdk"):
        target = tmp_path / folder
        target.mkdir()
        for child in sdk.locate_file(folder).iterdir():
            if child.name not in ("sdk", "__pycache__"):
                (target / child.name).symlink_to(child)

    for name in ("zulu", "alpha"):
        dist = tmp_path / f"{name}-1.dist-info"
        dist.mkdir()
        (dist / "METADATA").write_text(f"Name: {name}\nVersion: 1\n")
        (dist / "entry_points.txt").write_text(
            f"[apache_airflow_provider]\ninfo = {name}:info\n"
        )
        (tmp_path / f"{name}.py").write_text(
            dedent("""
                def info():
                    return {
                        "package-name": __name__,
                        "name": __name__,
                        "description": "SDK extensions",
                        "task-decorators": [
                            {"name": "sample", "class-name": __name__ + ".sample"},
                            {"name": "unused_" + __name__, "class-name": "unused_provider.callback"},
                        ],
                        "connection-types": [
                            {"connection-type": "sample", "hook-class-name": __name__ + ".Hook"},
                            {"connection-type": "unused_" + __name__, "hook-class-name": "unused_provider.Hook"},
                        ],
                        "asset-uris": [
                            {"schemes": ["sample"], "handler": __name__ + ".normalize",
                             "factory": __name__ + ".factory"},
                            {"schemes": ["identity"], "handler": None},
                        ],
                    }

                def sample():
                    return __name__

                def normalize(parts):
                    return parts._replace(path="/" + __name__)

                def factory(*, extra):
                    from airflow.sdk import Asset
                    return Asset(name=__name__, extra=extra)

                class Hook:
                    conn_type = "sample"
                    conn_name_attr = "sample_id"
                    hook_name = "Sample"

                    def __init__(self, sample_id, flag):
                        self.result = (__name__, sample_id, flag)
            """)
        )
    (tmp_path / "unused_provider.py").write_text(
        "from pathlib import Path\nPath('unexpected-import').touch()\n"
    )
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            dedent("""
                import sys
                from pathlib import Path
                if sys.argv[1] == "riir":
                    from importlib.util import find_spec
                    from airflow.sdk.configuration import conf
                    from airflow.sdk import ObjectStoragePath

                    Path("airflow/sdk/providers_manager_runtime.py").unlink()
                    sys.modules.pop("airflow.sdk.providers_manager_runtime")
                    assert find_spec("airflow.sdk.providers_manager_runtime") is None

                    from riir_airflow import _bootstrap
                    _bootstrap.activate()

                from airflow.sdk import Asset, Connection, task
                from airflow.sdk.lineage import HookLineageCollector

                assert task.sample() == "alpha"
                assert task.sample is task.sample
                connection = Connection(conn_id="example", conn_type="sample")
                assert connection.get_hook(hook_params={"flag": 42}).result == ("alpha", "example", 42)
                assert Asset(uri="sample://host/x").normalized_uri == "sample://host/zulu"
                assert Asset(uri="identity://host/x").normalized_uri == "identity://host/x"
                asset = HookLineageCollector().create_asset(scheme="sample", asset_extra={"n": 1})
                assert asset.name == "zulu" and asset.extra == {"n": 1}
                assert not Path("unexpected-import").exists()
            """),
            mode,
        ],
        cwd=tmp_path,
        env={**os.environ, "AIRFLOW_HOME": str(tmp_path)},
        capture_output=True,
        text=True,
        timeout=90,
    )
    assert result.returncode == 0, result.stdout + result.stderr
