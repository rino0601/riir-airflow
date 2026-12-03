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
        import riir_airflow.scheduler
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

import riir_airflow.scheduler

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
