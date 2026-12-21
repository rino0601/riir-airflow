import asyncio
import copy
import inspect
import logging
import multiprocessing
import os
import pickle
import weakref
from unittest import TestCase

import pytest

if os.environ.get("VARIABLE_PROBE_NATIVE") == "True":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

from airflow.providers.common.compat.sdk import Variable as ProviderVariable
from airflow.sdk import (
    DAG,
    NEVER_EXPIRE,
    Connection,
    Variable,
    get_current_context,
    task,
)
from airflow.sdk.definitions.mappedoperator import is_mappable_value
from airflow.sdk.definitions.variable import Variable as ModuleVariable
from airflow.sdk.exceptions import (
    AirflowNotFoundException,
    AirflowRuntimeError,
    AirflowSecretsBackendAccessDenied,
    ErrorType,
)
from variable_secrets import ThreadBoundConnection, connection_stage, waiting_lookup

PREFIX = "variable_probe_db_"
KEY = PREFIX + "key"


with DAG("variable_probe", schedule=None) as dag:

    def verify_variable():
        from airflow.sdk.serde import deserialize, serialize

        assert Variable is ModuleVariable is ProviderVariable
        assert str(inspect.signature(Variable)) == (
            "(key: 'str', value: 'Any | None' = None, description: 'str | None' = None) -> None"
        )
        with pytest.raises(TypeError):
            Variable()
        blank = Variable(key="example")
        assert repr(blank) == "Variable(key='example', value=None, description=None)"
        assert weakref.ref(blank)() is blank
        with pytest.raises(AttributeError):
            blank.extra = True
        with pytest.raises(TypeError):
            hash(blank)
        blank.value = blank
        assert repr(blank) == "Variable(key='example', value=..., description=None)"

        class CustomVariable(Variable):
            pass

        child = CustomVariable("example", {"id": 1})
        assert child != Variable("example", {"id": 1})
        assert (
            repr(child)
            == "CustomVariable(key='example', value={'id': 1}, description=None)"
        )
        assert copy.replace(child, description="changed") == CustomVariable(
            "example", {"id": 1}, "changed"
        )
        assert child.description is None
        record = Variable(KEY, "initial", "description")
        assert pickle.loads(pickle.dumps(record)) == record
        payload = serialize(record)
        assert payload == {
            "__classname__": "airflow.sdk.definitions.variable.Variable",
            "__version__": 0,
            "__data__": {"key": KEY, "value": "initial", "description": "description"},
        }
        assert deserialize(payload) == record
        with pytest.raises(TypeError):
            deserialize({**payload, "__version__": 1})
        assert (record.key, record.value, record.description) == (
            KEY,
            "initial",
            "description",
        )

        assert Variable.get("variable_probe_env", deserialize_json=True) == {
            "source": "environment"
        }
        assert "variable_probe_env" not in Variable.keys("variable_probe_env")
        assert Variable.get("variable_probe_missing", default=None) is None
        missing_default = inspect.signature(Variable.get).parameters["default"].default
        with pytest.raises(AirflowRuntimeError) as error:
            Variable.get("variable_probe_missing", default=missing_default)
        assert error.value.error.error == ErrorType.VARIABLE_NOT_FOUND
        if os.environ["VARIABLE_PROBE_NATIVE"] == "True":
            from airflow.providers.common.compat.sdk import XCom
            from airflow.sdk.execution_time.context import set_current_context

            context = get_current_context()
            with TestCase().assertLogs("task", level="DEBUG") as captured:
                assert (
                    ProviderVariable.get("variable_probe_fallback")
                    == "fallback backend"
                )
                assert (
                    XCom.get_one(
                        key="missing",
                        dag_id="variable_probe",
                        task_id="verify_contract",
                        run_id=context["run_id"],
                        map_index=-1,
                    )
                    is None
                )
                first = set_current_context({"id": 1})
                second = set_current_context({"id": 2})
                first.__enter__()
                second.__enter__()
                first.__exit__(None, None, None)
                second.__exit__(None, None, None)

            error, missing, first_warning, second_warning = captured.records
            assert error.levelno == logging.ERROR
            assert "VariableProbeBackend" in error.getMessage()
            assert error.exc_info[0] is RuntimeError
            assert str(error.exc_info[1]) == "variable probe backend unavailable"
            assert error.exc_info[2] is not None
            assert missing.levelno == logging.DEBUG
            assert missing.getMessage() == "No XCom value found; defaulting to None."
            assert (
                missing.key,
                missing.dag_id,
                missing.task_id,
                missing.run_id,
                missing.map_index,
            ) == ("missing", "variable_probe", "verify_contract", context["run_id"], -1)
            assert first_warning.levelno == second_warning.levelno == logging.WARNING
            assert first_warning.expected == second_warning.got == {"id": 1}
            assert first_warning.got == second_warning.expected == {"id": 2}
        else:
            assert Variable.get("variable_probe_fallback") == "fallback backend"
        with pytest.raises(
            AirflowSecretsBackendAccessDenied, match="denied by variable probe"
        ):
            Variable.get("variable_probe_denied", default="default")

        prefix = bytearray(b"\xff")
        retry = Variable.keys(prefix)
        with pytest.raises(ValueError):
            len(retry)
        prefix[:] = PREFIX.encode()
        keys = Variable.keys(PREFIX)
        assert (
            Variable.set(KEY, {"count": 1}, "description", serialize_json=True) is None
        )
        assert is_mappable_value(keys)
        assert len(retry) == 1
        assert keys[-1] == KEY
        assert keys[:] == [KEY]
        assert list(keys) == [KEY]
        assert Variable.get(KEY) == '{\n  "count": 1\n}'
        assert Variable.get(KEY, deserialize_json=True) == {"count": 1}

        async def use_async():
            context = get_current_context()
            assert await Variable.aget("variable_probe_fallback") == "fallback backend"
            with pytest.raises(
                AirflowSecretsBackendAccessDenied, match="denied by variable probe"
            ):
                await Variable.aget("variable_probe_denied", default="default")

            entered = asyncio.Event()

            async def wait_for_variable():
                token = waiting_lookup.set((asyncio.current_task(), context, entered))
                try:
                    return await Variable.aget("variable_probe_wait")
                finally:
                    waiting_lookup.reset(token)

            waiting = asyncio.create_task(wait_for_variable())
            await asyncio.wait_for(entered.wait(), timeout=5)
            waiting.cancel()
            with pytest.raises(asyncio.CancelledError):
                await waiting

            pending = Variable.aget(KEY, deserialize_json=True)
            assert inspect.iscoroutine(pending)
            assert await pending == {"count": 1}
            assert await Variable.aset(KEY, {"count": 2}, serialize_json=True) is None
            assert await Variable.aget(KEY, deserialize_json=True) == {"count": 2}
            assert await Variable.akeys(PREFIX) == [KEY]
            assert get_current_context() is context
            assert context["var"]["json"].get(KEY) == {"count": 2}
            assert context["var"]["value"].get(KEY) == '{\n  "count": 2\n}'
            assert await Variable.adelete(KEY) is None
            assert await Variable.aget(KEY, default=None) is None
            assert await Variable.akeys(PREFIX) == []

        asyncio.run(use_async())
        assert list(keys) == [KEY]
        Variable.set(KEY, "plain")
        assert Variable.get(KEY) == "plain"
        assert Variable.delete(KEY) is None
        assert Variable.get(KEY, default="fallback") == "fallback"

    def verify_connection():
        conn_id = "connection_probe_db"
        context = get_current_context()
        assert context["conn"].connection_probe_db == Connection.get(conn_id)
        assert context["conn"].get(conn_id).schema == "example"
        assert context["conn"].get("connection_probe_missing", "default") == "default"
        assert Connection.get("connection_probe_fallback").extra_dejson == {
            "path": "/tmp"
        }
        with pytest.raises(
            AirflowSecretsBackendAccessDenied, match="denied by connection probe"
        ):
            Connection.get("connection_probe_denied")

        async def use_async():
            connection_stage.set(asyncio.get_running_loop())
            bound = await Connection.async_get("connection_probe_thread")
            assert isinstance(bound, ThreadBoundConnection)
            assert connection_stage.get() == "uri"
            db = await Connection.async_get(conn_id)
            assert (db.host, db.port, db.password) == ("database", 5432, "probe-secret")
            assert await db.aextra_dejson() == {"sslmode": "require"}
            assert (await db.aget_uri()).endswith("/example?sslmode=require")
            with pytest.raises(
                AirflowSecretsBackendAccessDenied, match="denied by connection probe"
            ):
                await Connection.async_get("connection_probe_denied")
            with pytest.raises(
                AirflowNotFoundException, match="connection_probe_missing"
            ):
                await Connection.async_get("connection_probe_missing")

        asyncio.run(use_async())

    def verify_state_store():
        context = get_current_context()
        store = context["task_state_store"]
        assert store.get("context_probe", "missing") == "missing"
        store.set("context_probe", {"synced": True}, retention=NEVER_EXPIRE)
        assert store.get("context_probe") == {"synced": True}

        async def use_async():
            assert get_current_context() is context
            assert await store.aget("context_probe") == {"synced": True}
            await store.aset("context_probe", 42, retention=NEVER_EXPIRE)
            assert await store.aget("context_probe") == 42
            await store.adelete("context_probe")
            assert await store.aget("context_probe", "missing") == "missing"

        asyncio.run(use_async())

    @task
    def verify_contract():
        verify_state_store()
        verify_variable()
        verify_connection()

    verify_contract()


if __name__ == "__main__":
    multiprocessing.set_start_method("spawn")
    result = dag.test(use_executor=True)
    assert result.state == "success", result.state
