from datetime import datetime

from airflow.sdk import DAG, task

with DAG(
    "schedule_probe",
    schedule="@daily",
    start_date=datetime(2025, 1, 1),
    catchup=False,
    max_active_runs=1,
) as dag:

    @task
    def work():
        import os
        import socket

        with socket.create_connection(
            ("127.0.0.1", int(os.environ["PROBE_PORT"])), timeout=60
        ) as conn:
            conn.sendall(b"1")
            assert conn.recv(1) == b"2"

    @task
    def finish():
        import os
        from pathlib import Path

        Path(os.environ["AIRFLOW_HOME"], "finished").write_text("done")

    work() >> finish()
