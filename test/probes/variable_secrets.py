import asyncio
import threading
from contextvars import ContextVar

from airflow.sdk import get_current_context
from airflow.sdk.bases.secrets_backend import BaseSecretsBackend
from airflow.sdk.exceptions import AirflowSecretsBackendAccessDenied

waiting_lookup = ContextVar("waiting_lookup")
connection_stage = ContextVar("connection_stage")


class ThreadBoundConnection:
    password = extra = None

    def get_uri(self):
        assert connection_stage.get() is threading.current_thread()
        connection_stage.set("uri")
        return "http://example.org"


class VariableProbeBackend(BaseSecretsBackend):
    def get_connection(self, conn_id, team_name=None):
        if conn_id == "connection_probe_thread":
            ready = threading.Event()
            connection_stage.get().call_soon_threadsafe(ready.set)
            assert ready.wait(timeout=5)
            connection_stage.set(threading.current_thread())
            return ThreadBoundConnection()
        if conn_id == "connection_probe_denied":
            raise AirflowSecretsBackendAccessDenied("denied by connection probe")
        if conn_id == "connection_probe_fallback":
            raise RuntimeError("connection probe backend unavailable")
        return None

    def get_variable(self, key):
        if key == "variable_probe_denied":
            raise AirflowSecretsBackendAccessDenied("denied by variable probe")
        if key == "variable_probe_fallback":
            raise RuntimeError("variable probe backend unavailable")
        return None

    async def aget_variable(self, key):
        if key == "variable_probe_wait":
            task, context, entered = waiting_lookup.get()
            assert asyncio.current_task() is task
            assert get_current_context() is context
            entered.set()
            await asyncio.Future()
        return self.get_variable(key)
