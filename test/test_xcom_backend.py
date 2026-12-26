import os
import subprocess
import sys

import pytest


@pytest.mark.parametrize("activate", [False, True], ids=["airflow", "riir"])
@pytest.mark.parametrize(
    "backend",
    [
        "airflow.sdk.execution_time.xcom.BaseXCom",
        "",
        "backend.CustomBackend",
        "backend.InvalidBackend",
    ],
    ids=["default", "empty", "custom", "invalid"],
)
def test_xcom_backend_contract(tmp_path, activate, backend):
    (tmp_path / "backend.py").write_text(
        """\
from airflow.sdk.bases.xcom import BaseXCom


class CustomBackend(BaseXCom):
    @staticmethod
    def serialize_value(value, **kwargs):
        return BaseXCom.serialize_value({"custom": value}, **kwargs)


class InvalidBackend:
    pass
"""
    )
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            f"activate = {activate!r}\n"
            f"backend = {backend!r}\n"
            """
import sys
from types import SimpleNamespace

try:
    if activate:
        from riir_airflow import _bootstrap

        _bootstrap.activate()
    from airflow.sdk.execution_time import xcom
except TypeError as error:
    assert backend == "backend.InvalidBackend"
    assert str(error) == (
        "Your custom XCom class `InvalidBackend` is not a subclass of `BaseXCom`."
    )
else:
    from airflow.providers.common.compat.sdk import XCom as ProviderXCom
    from airflow.sdk import dag, task
    from airflow.sdk.bases.xcom import BaseXCom
    from airflow.sdk.execution_time.xcom import XCom, resolve_xcom_backend

    assert backend != "backend.InvalidBackend"
    assert xcom.BaseXCom is BaseXCom
    assert xcom.resolve_xcom_backend is resolve_xcom_backend
    assert resolve_xcom_backend() is XCom is ProviderXCom
    if backend == "backend.CustomBackend":
        from backend import CustomBackend

        assert XCom is CustomBackend
        expected = {"custom": (1, 2)}
    else:
        assert XCom is BaseXCom
        expected = (1, 2)
    serialized = XCom.serialize_value((1, 2))
    assert XCom.deserialize_value(SimpleNamespace(value=serialized)) == expected

    @dag(schedule=None)
    def xcom_dag():
        @task
        def produce():
            return (1, 2)

        produce()

    assert xcom_dag().get_task("produce").task_id == "produce"

if not activate:
    assert "riir_airflow" not in sys.modules
""",
        ],
        cwd=tmp_path,
        env={**os.environ, "AIRFLOW__CORE__XCOM_BACKEND": backend},
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


def test_activation_preserves_preloaded_backend():
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            """
from airflow.providers.common.compat.sdk import XCom as PreloadedXCom
from airflow.sdk.bases.xcom import BaseXCom as PreloadedBase
from airflow.sdk.execution_time import xcom as preloaded

from riir_airflow import _bootstrap

_bootstrap.activate()

from airflow.providers.common.compat.sdk import XCom
from airflow.sdk.bases.xcom import BaseXCom
from airflow.sdk.execution_time import xcom

assert xcom is preloaded
assert XCom is PreloadedXCom is xcom.resolve_xcom_backend()
assert BaseXCom is PreloadedBase is xcom.BaseXCom
""",
        ],
        env={
            **os.environ,
            "AIRFLOW__CORE__XCOM_BACKEND": "airflow.sdk.execution_time.xcom.BaseXCom",
        },
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


def test_native_xcom_coordinate_path():
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            """
import hashlib
import inspect
from uuid import UUID

from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.sdk.bases.xcom import XComCoordinate

coordinate = XComCoordinate("dag", "run", "task", UUID(int=1))
assert str(inspect.signature(XComCoordinate.build_path)) == (
    "(self, prefix, key, *, suffix='', max_length=1024)"
)
assert str(inspect.signature(coordinate.build_path)) == (
    "(prefix, key, *, suffix='', max_length=1024)"
)
expected = "s3://bucket/dag/run/task/ti-00000000-0000-0000-0000-000000000001/a%2Fb.json"
assert coordinate.build_path("s3://bucket/", "a/b", suffix=".json") == expected
assert XComCoordinate.build_path(
    self=coordinate, prefix="s3://bucket/", key="a/b", suffix=".json"
) == expected
long_coordinate = XComCoordinate("é" * 40, "run", "task", coordinate.ti_id)
path = long_coordinate.build_path("s3://bucket/", "a/b", suffix=".json", max_length=80)
assert len(path.encode()) <= 80
assert path.endswith("/ti-00000000-0000-0000-0000-000000000001/a%2Fb.json")

base = f"dag/run/task/ti-{coordinate.ti_id}"
assert coordinate.build_path("/", "..") == f"{base}/%2E%2E"
assert coordinate.build_path("", "") == base
key = "é" * 33 + "ab"
assert coordinate.build_path("", key) == base + "/" + "%C3%A9" * 33 + "ab"
key += "c"
assert coordinate.build_path("", key) == base + "/" + hashlib.sha256(key.encode()).hexdigest()

tied = XComCoordinate("1234567é", "abcdefghi", "", coordinate.ti_id)
full = f"1234567é/abcdefghi/ti-{coordinate.ti_id}/k"
limit = len(full.encode())
assert tied.build_path("", "k", max_length=limit) == full
assert tied.build_path("", "k", max_length=limit - 1) == full.replace("é", "")
assert tied.build_path("", "k", max_length=limit - 3) == full.replace("é", "").replace("hi/", "h/")
try:
    tied.build_path("", "k", max_length=limit - 4)
except ValueError as error:
    assert str(error) == f"Cannot fit an XCom path for key 'k' in {limit - 4} bytes under ''"
else:
    raise AssertionError("Path exceeded its byte limit")

writer = XComCoordinate("dag", "run", "task")
first = writer.build_path("", "k")
assert first.startswith("dag/run/task/write-") and first.endswith("/k")
assert UUID(first.split("/")[-2].removeprefix("write-")).version == 4
assert first != writer.build_path("", "k")
""",
        ],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


def test_native_xcom_async_backend_contract():
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            """
import asyncio
import inspect
from contextvars import ContextVar
from types import SimpleNamespace, coroutine

from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.sdk.bases.xcom import BaseXCom

expected_signature = "(*, ti_key, key)"
assert str(inspect.signature(BaseXCom.aget_value)) == expected_signature
assert str(inspect.signature(BaseXCom.aset)) == (
    "(key, value, *, dag_id, task_id, run_id, map_index=-1, dag_result=False)"
)
assert str(inspect.signature(BaseXCom.aget_one)) == (
    "(*, key, dag_id, task_id, run_id, map_index=None, include_prior_dates=False)"
)

assert str(inspect.signature(BaseXCom.aget_all)) == (
    "(*, key, dag_id, task_id, run_id, include_prior_dates=False)"
)

token = ContextVar("xcom_test")
ti_key = SimpleNamespace(dag_id="dag", task_id="task", run_id="run", map_index=2)
error = ValueError("backend read failed")


class Backend(BaseXCom):
    @classmethod
    def aget_one(cls, *, key, dag_id, task_id, run_id, map_index):
        assert (dag_id, task_id, run_id, map_index) == ("dag", "task", "run", 2)
        return cls.read(key)


async def main():
    started = asyncio.Event()
    release = asyncio.Event()
    recovering = asyncio.Event()
    interrupted = []

    class CustomBackend(Backend):
        @classmethod
        @coroutine
        def read(cls, key):
            assert asyncio.current_task() is reader
            assert token.get() == "caller"
            started.set()
            try:
                yield from release.wait().__await__()
            except asyncio.CancelledError as exc:
                interrupted.append(exc.args)
                if key != "recover":
                    raise
                recovering.set()
                yield from release.wait().__await__()
                return cls, "recovered"
            if key == "error":
                raise error
            return cls, key

    assert inspect.iscoroutinefunction(CustomBackend.aget_value)
    assert str(inspect.signature(CustomBackend.aget_value)) == expected_signature
    token.set("caller")
    for key in ("ok", "error", "cancel", "recover"):
        started.clear()
        release.clear()
        read = CustomBackend.aget_value(ti_key=ti_key, key=key)
        assert inspect.iscoroutine(read)
        assert not started.is_set()
        reader = asyncio.create_task(read)
        await started.wait()
        if key in ("cancel", "recover"):
            reader.cancel("reader cancelled")
            if key == "recover":
                await recovering.wait()
                release.set()
        else:
            release.set()
        try:
            value = await reader
        except ValueError as caught:
            assert key == "error"
            assert caught is error
        except asyncio.CancelledError as caught:
            assert key == "cancel"
            assert caught.args == ("reader cancelled",)
        else:
            assert key in ("ok", "recover")
            assert value == (CustomBackend, "recovered" if key == "recover" else key)
    assert interrupted == [("reader cancelled",), ("reader cancelled",)]

    class FailingWriter(BaseXCom):
        @classmethod
        def store_value(cls, coordinate, key, value):
            assert token.get() == "caller"
            raise error

    try:
        await FailingWriter.aset("key", "value", dag_id="dag", task_id="task", run_id="run")
    except ValueError as caught:
        assert caught is error
    else:
        raise AssertionError("aset suppressed the backend exception")


asyncio.run(main())
""",
        ],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
