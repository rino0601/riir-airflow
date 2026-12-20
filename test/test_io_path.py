import subprocess
import sys
from textwrap import dedent


def _run(code: str) -> None:
    result = subprocess.run(
        [sys.executable, "-c", dedent(code)],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


def test_object_storage_path_contract():
    _run(
        """
        import tempfile
        from pathlib import Path

        from riir_airflow import _bootstrap

        _bootstrap.activate()
        from airflow.sdk import ObjectStoragePath as sdk_path
        from airflow.sdk.io.path import ObjectStoragePath as module_path

        assert sdk_path is module_path
        assert sdk_path.__version__ == 1

        remote = sdk_path("s3://aws_default@bucket/prefix")
        assert remote.protocol == "s3"
        assert remote.conn_id == "aws_default"
        assert remote.bucket == "bucket"
        assert remote.key == "prefix"
        assert str(remote) == "s3://aws_default@bucket/prefix"
        assert (remote / "child").conn_id == "aws_default"
        assert remote.with_suffix(".txt").conn_id == "aws_default"

        class RemotePath:
            def __fspath__(self):
                return "s3://aws_default@bucket/prefix"

        assert str(sdk_path(RemotePath())) == str(remote)
        overridden = sdk_path(RemotePath(), conn_id="other")
        assert overridden.conn_id == "other"
        assert overridden.bucket == "bucket"

        with tempfile.TemporaryDirectory() as root_dir:
            root = sdk_path(Path(root_dir).as_uri())
            source = root / "source.txt"
            source.write_text("lineage")
            assert source.read_text() == "lineage"
            assert sdk_path(Path(root_dir) / "source.txt").read_text() == "lineage"
            assert source.exists()
            assert source.is_file()
            assert source.stat().st_size == len("lineage")

            copy = root / "copy.txt"
            source.copy(copy)
            assert copy.read_text() == "lineage"

            moved = root / "moved.txt"
            copy.move(moved)
            assert moved.read_text() == "lineage"
            assert not copy.exists()

            state = source.serialize()
            assert sdk_path.deserialize(state, 1) == source

        assert sdk_path.cwd()
        """
    )


def test_object_storage_path_preloaded_identity():
    _run(
        """
        from airflow.sdk.io.path import ObjectStoragePath as before

        from riir_airflow import _bootstrap

        _bootstrap.activate()
        from airflow.sdk import ObjectStoragePath as sdk_path
        from airflow.sdk.io.path import ObjectStoragePath as after

        assert sdk_path is before
        assert after is before
        """
    )
