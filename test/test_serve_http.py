"""Exercise the installed console script and the default HTTP listener."""

import http.client
import json
import os
import signal
import socket
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path

import pytest

pytestmark = pytest.mark.skipif(os.name != "posix", reason="Uses Unix process signals")
STARTUP_TIMEOUT = 60


def cli(port, mode="dev", executable=None):
    executable = executable or Path(sys.executable).with_name("riir-airflow")
    return [str(executable), "--mode", mode, "serve", "--port", str(port)]


def free_port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def http_request(port, method, path, *, headers=None, body=None):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
    try:
        connection.request(
            method, path, body, {"Host": "test.example:8080", **(headers or {})}
        )
        response = connection.getresponse()
        return response.status, response.getheaders(), response.read()
    finally:
        connection.close()


def request(port, method, path):
    status, headers, body = http_request(port, method, path)
    return (
        status,
        {
            name.lower(): value
            for name, value in headers
            if name.lower() in {"content-type", "content-length", "allow", "location"}
        },
        body,
    )


@contextmanager
def server(directory, port, env=None, mode="dev", executable=None):
    command = cli(port, mode=mode, executable=executable)
    with (directory / f"serve-{port}.log").open("w+") as log:
        process = subprocess.Popen(
            command,
            cwd=directory,
            stdout=log,
            stderr=log,
            start_new_session=True,
            env=env,
        )
        try:
            deadline = time.monotonic() + STARTUP_TIMEOUT
            while process.poll() is None and time.monotonic() < deadline:
                try:
                    if request(port, "GET", "/health")[0] == 200:
                        break
                except (OSError, http.client.HTTPException):
                    pass
            else:
                log.seek(0)
                pytest.fail(f"Server did not become ready:\n{log.read()}")
            yield process
        finally:
            try:
                os.killpg(process.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=5)


def test_installed_server_shared_http_routes(tmp_path, standalone_runtime):
    _, executable, env = standalone_runtime
    paths = [
        ("GET", "/health", 200),
        ("GET", "/show", 404),
        ("GET", "/%73how?ignored=yes", 404),
        ("HEAD", "/show", 404),
        ("HEAD", "/health", 405),
        ("POST", "/show", 404),
        ("OPTIONS", "/health", 405),
        ("GET", "/missing", 404),
        ("HEAD", "/missing", 404),
        ("POST", "/health//?keep=%2F", 307),
        ("POST", "/show//?keep=%2F", 404),
        ("GET", "/airflow-other", 404),
        ("GET", "/airflow", 503),
        ("GET", "/airflow/", 503),
        ("GET", "/airflow/api/v2/dags", 503),
    ]
    port = free_port()
    with server(tmp_path, port, env=env, executable=executable):
        for method, path, status in paths:
            response = request(port, method, path)
            assert response[0] == status, (method, path, response)
        assert request(port, "GET", "/health")[2] == b'{"status":"healthy"}'


@pytest.mark.parametrize("shutdown_signal", [signal.SIGINT, signal.SIGTERM])
def test_collision_and_shutdown(tmp_path, shutdown_signal, standalone_runtime):
    _, executable, env = standalone_runtime
    port = free_port()
    with server(tmp_path, port, env=env, executable=executable) as process:
        collision = subprocess.run(
            cli(port, executable=executable),
            env=env,
            capture_output=True,
            text=True,
            timeout=10,
        )
        assert collision.returncode != 0
        assert f"Could not bind 127.0.0.1:{port}" in collision.stderr
        assert request(port, "GET", "/health")[0] == 200

        # Keep an idle HTTP connection open while the listener shuts down.
        with socket.create_connection(("127.0.0.1", port), timeout=2):
            process.send_signal(shutdown_signal)
            assert process.wait(timeout=5) == 0

    with server(tmp_path, port, env=env, executable=executable):
        assert request(port, "GET", "/health")[0] == 200


@pytest.mark.parametrize("mode", ["dev", "prod"])
def test_health_available_without_airflow_in_both_modes(
    tmp_path, standalone_runtime, mode
):
    _, executable, env = standalone_runtime
    port = free_port()
    (tmp_path / "airflow.py").write_text("raise RuntimeError('unrelated module')")
    env = {**env, "PYTHONPATH": str(tmp_path)}
    with server(tmp_path, port, env=env, mode=mode, executable=executable):
        assert request(port, "GET", "/health")[0] == 200
        status, headers, body = request(port, "GET", "/airflow/api/v2/monitor/health")
        assert status == 503
        assert headers["content-type"] == "text/html; charset=utf-8"
        assert b"uv add 'riir-airflow[compat,api-server]'" in body


@pytest.fixture
def isolated_airflow(tmp_path):
    # Airflow config can name a database, config file, plugins, or secrets backend.
    env = {
        key: value
        for key, value in os.environ.items()
        if not key.upper().startswith(("AIRFLOW", "RIIR_"))
        and key.upper() != "PYTHONPATH"
    }
    password_file = tmp_path / "passwords.json"
    password_file.write_text(json.dumps({"tester": "test-password"}))
    return {
        **env,
        "AIRFLOW_HOME": str(tmp_path),
        "AIRFLOW__DATABASE__SQL_ALCHEMY_CONN": f"sqlite:///{tmp_path / 'airflow.db'}",
        "AIRFLOW__CORE__LOAD_EXAMPLES": "False",
        "AIRFLOW__CORE__SIMPLE_AUTH_MANAGER_USERS": "tester:admin",
        "AIRFLOW__CORE__SIMPLE_AUTH_MANAGER_PASSWORDS_FILE": str(password_file),
        "AIRFLOW__CORE__SIMPLE_AUTH_MANAGER_ALL_ADMINS": "False",
        "AIRFLOW__API_AUTH__JWT_SECRET": "local-differential-test-signing-key",
    }


def comparable(response):
    status, headers, body = response
    # Exclude server identity, dates, and connection/framing headers.
    # Retain every selected header value in wire order.
    selected = {}
    for name, value in headers:
        name = name.lower()
        if name in {
            "allow",
            "cache-control",
            "content-encoding",
            "content-length",
            "content-type",
            "location",
            "set-cookie",
            "vary",
            "www-authenticate",
        }:
            selected.setdefault(name, []).append(value)
    if selected.get("content-type", [""])[0].startswith("application/json"):
        body = json.loads(body)
    return status, selected, body


def login(port, password):
    return http_request(
        port,
        "POST",
        "/airflow/auth/token",
        headers={"Content-Type": "application/json"},
        body=json.dumps({"username": "tester", "password": password}),
    )


def test_installed_airflow_initialization_error(tmp_path, isolated_airflow):
    (tmp_path / "airflow.py").write_text(
        "raise RuntimeError('broken Airflow installation')"
    )
    result = subprocess.run(
        cli(free_port()),
        env={**isolated_airflow, "PYTHONPATH": str(tmp_path)},
        capture_output=True,
        text=True,
        timeout=STARTUP_TIMEOUT,
    )
    assert result.returncode != 0
    assert "broken Airflow installation" in result.stderr


@pytest.mark.differential
@pytest.mark.parametrize("mode", ["dev", "prod"])
def test_real_airflow_fallback_through_default_server(tmp_path, isolated_airflow, mode):
    port = free_port()
    with server(tmp_path, port, env=isolated_airflow, mode=mode) as process:
        assert request(port, "GET", "/airflow-other")[0] == 404
        denied = comparable(login(port, "wrong-password"))
        assert denied[0] == 401
        status, headers, body = comparable(login(port, "test-password"))
        assert status == 201
        token = body.pop("access_token")
        assert token
        headers.pop("content-length")
        auth = {"Authorization": f"Bearer {token}"}

        dags = "/airflow/api/v2/dags"
        cases = [
            (dags, auth, 200),
            (dags, {}, 401),
            (dags + "?limit=not%20an%20integer", auth, 422),
            ("/airflow/docs", {}, 200),
            ("/airflow?keep=%2F&keep=%2B", {}, 307),
            ("/airflow/api/v2/no-such-route", auth, 404),
        ]

        def fetch(case):
            path, request_headers, expected_status = case
            response = comparable(
                http_request(port, "GET", path, headers=request_headers)
            )
            assert response[0] == expected_status, (path, response)
            return response

        with ThreadPoolExecutor(max_workers=4) as pool:
            results = list(pool.map(fetch, cases))

        assert results[0][2] == {"dags": [], "total_entries": 0}
        assert "not an integer" in str(results[2][2])
        assert b"/airflow/openapi.json" in results[3][2]
        assert b"<html" in fetch(("/airflow/", auth, 200))[2].lower()
        assert fetch(("/airflow/openapi.json", {}, 200))[2]["paths"]
        assert results[4][1]["location"] == [
            "http://test.example:8080/airflow/?keep=%2F&keep=%2B"
        ]
        process.send_signal(signal.SIGTERM)
        assert process.wait(timeout=10) == 0
