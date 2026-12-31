import os
import subprocess
import sys

import pytest


@pytest.mark.parametrize(
    "startup",
    [
        "",
        "from riir_airflow import _bootstrap\n_bootstrap.activate()",
    ],
    ids=["airflow", "riir"],
)
def test_core_secrets_backend_contract(startup, tmp_path):
    subprocess.run(
        [
            sys.executable,
            "-c",
            startup
            + """
import pytest

from airflow.configuration import initialize_secrets_backends
from airflow.models import Connection
from airflow.sdk import Connection as SDKConnection
from airflow.secrets import BaseSecretsBackend, DEFAULT_SECRETS_SEARCH_PATH
from airflow.secrets.base_secrets import (
    BaseSecretsBackend as CoreBackend,
    DEFAULT_SECRETS_SEARCH_PATH as CORE_SEARCH_PATH,
)
from airflow.secrets.environment_variables import EnvironmentVariablesBackend
from airflow.secrets.metastore import MetastoreBackend

assert BaseSecretsBackend is CoreBackend
assert DEFAULT_SECRETS_SEARCH_PATH is CORE_SEARCH_PATH
assert [type(backend) for backend in initialize_secrets_backends()] == [
    EnvironmentVariablesBackend, MetastoreBackend
]
assert issubclass(EnvironmentVariablesBackend, BaseSecretsBackend)
assert issubclass(MetastoreBackend, BaseSecretsBackend)

class LegacyBackend(BaseSecretsBackend):
    def get_conn_value(self, conn_id):
        return {
            "json": '  {"conn_type": "http", "host": "json.example"}  ',
            "uri": "http://uri.example",
            "empty": "",
        }.get(conn_id)

class TeamBackend(BaseSecretsBackend):
    def get_conn_value(self, conn_id, *, team_name=None):
        if team_name == "broken":
            raise TypeError("backend error")
        return f"http://{team_name}.example" if team_name else None

legacy = LegacyBackend()
for conn_id in ("json", "uri"):
    conn = legacy.get_connection(conn_id=conn_id, team_name="red")
    assert isinstance(conn, Connection)
    assert (conn.conn_id, conn.conn_type, conn.host) == (
        conn_id, "http", f"{conn_id}.example"
    )
assert legacy.get_connection("absent") is None
assert legacy.get_connection("empty") is None
assert legacy.build_path("prefix", "secret", sep=":") == "prefix:secret"
assert legacy.get_config("key") is None
with pytest.raises(NotImplementedError):
    legacy.get_variable("key")

team = TeamBackend()
assert team.get_connection("service", team_name="red").host == "red.example"
assert team.get_connection("service") is None
with pytest.raises(TypeError, match="backend error"):
    team.get_connection("service", team_name="broken")

env = EnvironmentVariablesBackend()
assert env.get_connection("riir_secrets_test").host == "env.example"
assert env.get_variable("riir_secrets_test") == "variable-value"

from airflow.sdk.bases.secrets_backend import BaseSecretsBackend as SDKBackend

class WorkerBackend(SDKBackend):
    def get_conn_value(self, conn_id):
        return "http://worker.example"

assert isinstance(WorkerBackend().get_connection("service"), SDKConnection)
""",
        ],
        env={
            **os.environ,
            "AIRFLOW_HOME": str(tmp_path),
            "AIRFLOW_CONN_RIIR_SECRETS_TEST": "http://env.example",
            "AIRFLOW_VAR_RIIR_SECRETS_TEST": "variable-value",
        },
        timeout=60,
        check=True,
    )


def test_custom_backend_without_airflow(compat_runtime):
    python, _, env = compat_runtime
    subprocess.run(
        [
            python,
            "-I",
            "-c",
            """
from riir_airflow._bootstrap import activate

activate()
from airflow.secrets.base_secrets import BaseSecretsBackend
from airflow.sdk import Connection
from airflow.sdk.configuration import initialize_secrets_backends
from airflow import configuration

class Legacy(BaseSecretsBackend):
    def get_conn_value(self, conn_id):
        if conn_id == "service":
            return " http://legacy.example "

class Scoped(BaseSecretsBackend):
    def get_conn_value(self, conn_id, **kwargs):
        team = kwargs["team_name"]
        if team == "denied":
            raise TypeError("denied")
        return '{"conn_type":"http","host":"' + team + '.example"}'

for load in (configuration.initialize_secrets_backends, configuration.ensure_secrets_loaded):
    assert load(default_backends=[]) == []
    scoped, legacy = load(default_backends=["__main__.Scoped", "__main__.Legacy"])
    assert isinstance(legacy, Legacy)
    service = scoped.get_connection("service", team_name="blue")
    assert isinstance(service, Connection)
    assert service.host == "blue.example"

legacy = Legacy()
assert legacy.get_connection("missing") is None
assert legacy.get_connection("service", team_name="red").host == "legacy.example"
backend, = initialize_secrets_backends(default_backends=["__main__.Scoped"])
conn = backend.get_connection("service", team_name="red")
assert isinstance(conn, Connection)
assert (conn.conn_id, conn.host) == ("service", "red.example")
try:
    backend.get_connection("service", team_name="denied")
except TypeError as exc:
    assert exc.args == ("denied",)
else:
    raise AssertionError("backend failure swallowed")
""",
        ],
        env=env,
        check=True,
        timeout=60,
    )
