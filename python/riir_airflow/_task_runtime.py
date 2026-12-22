# ruff: noqa: E402
"""Private SDK supervisor entry and outcome transport for the native executor."""

import json
import logging
import os
import random
import sys
import time
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from http import HTTPStatus
from urllib.parse import urljoin
from urllib.request import Request

from riir_airflow._bootstrap import activate

activate()

from airflow.api_fastapi.execution_api.datamodels.taskinstance import (
    TIEnterRunningPayload,
    TIStateUpdate,
)
from airflow.configuration import conf
from airflow.executors.workloads import ExecuteTask
from airflow.sdk.api.client import Client, ServerResponseError
from airflow.sdk.execution_time.supervisor import supervise_task
from pydantic import TypeAdapter

from riir_airflow import _lowlevel

_OUTCOME = TypeAdapter(TIStateUpdate)


def _sql_datetime(value):
    return value.astimezone(UTC).strftime("%Y-%m-%d %H:%M:%S.%f")


@dataclass(frozen=True)
class _NativeResponse:
    status_code: HTTPStatus


class _TransactionError(RuntimeError):
    response = _NativeResponse(HTTPStatus.SERVICE_UNAVAILABLE)


def _native_status(retry, function, *args):
    attempts = conf.getint("workers", "execution_api_retries") if retry else 1
    attempt = 1
    while True:
        try:
            return function(*args)
        except RuntimeError as error:
            if attempt >= attempts:
                raise _TransactionError(
                    "Native task metadata transaction could not be committed"
                ) from error
            minimum = conf.getfloat("workers", "execution_api_retry_wait_min")
            maximum = conf.getfloat("workers", "execution_api_retry_wait_max")
            ceiling = max(minimum, min(maximum, 2 ** (attempt - 1)))
            logging.getLogger(__name__).warning(
                "Retrying task metadata transaction after HTTP 503 (attempt %d)",
                attempt,
            )
            time.sleep(random.uniform(minimum, ceiling))
            attempt += 1


class OutcomeClient(Client):
    def __init__(self, database, generation, workload, server):
        super().__init__(base_url=server, token=workload.token)
        self.database = database
        self.generation = generation
        self.attempt = workload.ti.id
        self.state_path = f"task-instances/{self.attempt}/state"
        self.run_path = f"task-instances/{self.attempt}/run"

    def request(self, method, url, *args, retry=True, **kwargs):
        status = 0
        if method == "PATCH" and url == self.run_path:
            startup = TIEnterRunningPayload.model_validate_json(kwargs["content"])
            registered = _native_status(
                retry,
                _lowlevel.register_task_group,
                self.database,
                self.generation,
                startup.pid,
            )
            if not registered:
                status = HTTPStatus.CONFLICT
        elif method == "PATCH" and url == self.state_path:
            status = self._outcome(kwargs["content"], retry)

        if not status:
            # Start context and delegated outcomes still require the execution API.
            return super().request(method, url, *args, retry=retry, **kwargs)

        response = _NativeResponse(HTTPStatus(status))
        if status == HTTPStatus.CONFLICT:
            # The supervisor catches this SDK signal to discard stale outcomes.
            conflict = ServerResponseError(
                "Server returned error",
                request=Request(urljoin(str(self.base_url), url), method=method),
                response=response,
            )
            conflict.detail = {"reason": "invalid_state"}
            raise conflict
        return response

    def _outcome(self, content, retry):
        report = _OUTCOME.validate_json(content)
        payload = report.model_dump(mode="json", exclude_unset=True)
        end = getattr(report, "end_date", None)
        delay = getattr(report, "retry_delay_seconds", None)
        retry_at = None
        if end is not None:
            payload["end_date"] = _sql_datetime(end)
            if delay is not None:
                retry_at = _sql_datetime(end + timedelta(seconds=delay))
        content = json.dumps(payload, sort_keys=True, separators=(",", ":"))
        return _native_status(
            retry,
            _lowlevel.report_outcome,
            self.database,
            self.generation,
            self.attempt.hex,
            content,
            _lowlevel.uuid7_hex(),
            retry_at,
            _sql_datetime(datetime.now(UTC)),
        )


def run():
    database, generation, lease_fd = sys.argv[1:]
    os.set_inheritable(int(lease_fd), False)
    message = json.load(sys.stdin)
    workload = ExecuteTask.model_validate(message["workload"])
    if not _lowlevel.register_attempt(database, generation):
        raise SystemExit(1)
    with OutcomeClient(database, generation, workload, message["server"]) as client:
        raise SystemExit(
            supervise_task(
                ti=workload.ti,
                bundle_info=workload.bundle_info,
                dag_rel_path=workload.dag_rel_path,
                token=workload.token,
                log_path=workload.log_path,
                client=client,
                subprocess_logs_to_stdout=True,
            )
        )


if __name__ == "__main__":
    run()
