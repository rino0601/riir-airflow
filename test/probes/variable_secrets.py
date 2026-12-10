import asyncio
from contextvars import ContextVar

from airflow.sdk import get_current_context
from airflow.sdk.bases.secrets_backend import BaseSecretsBackend
from airflow.sdk.exceptions import AirflowSecretsBackendAccessDenied

waiting_lookup = ContextVar("waiting_lookup")


class VariableProbeBackend(BaseSecretsBackend):
    def get_connection(self, conn_id, team_name=None):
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
