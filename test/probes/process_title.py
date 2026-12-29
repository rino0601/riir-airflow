# ruff: noqa: E402
from __future__ import annotations

import base64
import ctypes
import json
import os
import sys
import uuid
from pathlib import Path

from riir_airflow._bootstrap import activate

activate()

from airflow.executors.base_executor import BaseExecutor
from airflow.executors.workloads import ExecuteTask
from airflow.executors.workloads.task import TaskInstanceDTO

TI_ID = uuid.UUID("8f14e45f-ea0b-4b8c-9c2d-3d4a5f6b7c8d")


def main(argv: list[str]) -> None:
    case, output = argv
    if case == "env":
        os.putenv("RIIR_PROCTITLE_PROBE", "from_putenv")
    ti = TaskInstanceDTO.model_construct(
        id=TI_ID,
        task_id="title_probe",
        dag_id="title_probe",
        run_id="manual__1",
        try_number=1,
        dag_version_id=uuid.UUID(int=0),
        pool_slots=1,
        priority_weight=1,
    )
    workload = ExecuteTask.model_construct(
        token="probe-token",
        dag_rel_path="",
        bundle_info=None,
        log_path=None,
        ti=ti,
        sentry_integration="",
    )
    custom = "L" * 500 if case == "custom" else None
    comm = Path("/proc/self/comm").read_bytes()
    try:
        BaseExecutor.run_workload(
            workload,
            server="http://localhost:8080/execution/",
            subprocess_logs_to_stdout=False,
            proctitle=custom,
        )
    except ValueError as error:
        error_type = type(error).__name__
    else:
        raise AssertionError("expected real supervisor validation error")
    title = custom if custom else f"airflow supervisor: {ti.id}"
    libc = ctypes.CDLL(None)
    libc.getenv.argtypes = [ctypes.c_char_p]
    libc.getenv.restype = ctypes.c_char_p
    env_ok = libc.getenv(b"PATH") == os.environ["PATH"].encode()
    if case == "env":
        env_ok = env_ok and libc.getenv(b"RIIR_PROCTITLE_PROBE") == b"from_putenv"
    Path(output).write_text(
        json.dumps(
            {
                "title": title,
                "cmdline": base64.b64encode(
                    Path("/proc/self/cmdline").read_bytes()
                ).decode(),
                "comm_before": comm.decode(),
                "comm_after": Path("/proc/self/comm").read_text(),
                "env_ok": env_ok,
                "error_type": error_type,
            }
        )
    )


if __name__ == "__main__":
    main(sys.argv[1:])
