import os
from datetime import datetime, timedelta

from airflow.sdk import DAG, ExceptionRetryPolicy, RetryAction, RetryRule, task

retry = os.environ.get("PROBE_RETRY") == "1"

with DAG(
    "schedule_probe",
    schedule="@daily",
    start_date=datetime(2025, 1, 1),
    catchup=False,
    max_active_runs=1,
) as dag:

    @task(
        retries=int(retry),
        retry_policy=ExceptionRetryPolicy(
            rules=[
                RetryRule(
                    exception="builtins.RuntimeError",
                    action=RetryAction.RETRY,
                    retry_delay=timedelta(seconds=120.25),
                    reason="retry 요청",
                )
            ]
        )
        if retry
        else None,
    )
    def work():
        import socket
        import sys
        from pathlib import Path

        from airflow.sdk import get_current_context

        home = Path(os.environ["AIRFLOW_HOME"])
        attempt = get_current_context()["ti"].try_number
        with (home / "attempts").open("a") as attempts:
            attempts.write(f"{attempt}\n")
        if attempt > 1:
            return
        if sys.platform.startswith("linux"):
            cmdline = Path(f"/proc/{os.getppid()}/cmdline").read_bytes()
            (home / "supervisor").write_bytes(cmdline.split(b"\0", 1)[0])
            assert os.environ["RIIR_PROCTITLE_LIVE"] == "live-value"

        with socket.create_connection(
            ("127.0.0.1", int(os.environ["PROBE_PORT"])), timeout=60
        ) as conn:
            conn.sendall(b"1")
            assert conn.recv(1) == b"2"

        if retry:
            raise RuntimeError("request a retry")

    @task
    def finish():
        from pathlib import Path

        Path(os.environ["AIRFLOW_HOME"], "finished").write_text("done")

    work() >> finish()
