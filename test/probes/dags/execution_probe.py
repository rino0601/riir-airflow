import os
from pathlib import Path

from airflow.sdk import DAG, get_current_context, task


def record(label):
    from airflow.sdk.execution_time.context import context_get_outlet_events

    context = get_current_context()
    assert context["ti"] is context["task_instance"]
    assert context_get_outlet_events(context) is context["outlet_events"]
    attempt = context["ti"].try_number
    with Path(os.environ["EXECUTION_PROBE_ATTEMPTS"]).open("a") as stream:
        stream.write(f"{label}:{attempt}\n")
    return attempt


with DAG("retry_probe", schedule=None, max_active_runs=1) as retry_dag:

    @task(retries=1, retry_delay=0)
    def retry_once():
        if record("retry") == 1:
            raise RuntimeError("first attempt fails")

    retry_once()

with DAG("failure_probe", schedule=None, max_active_runs=1) as failure_dag:

    @task(retries=1, retry_delay=0)
    def always_fail():
        record("failure")
        raise RuntimeError("every attempt fails")

    always_fail()
