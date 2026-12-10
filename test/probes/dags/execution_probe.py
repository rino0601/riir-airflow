import os
from pathlib import Path

from airflow.sdk import DAG, get_current_context, task


def record(label):
    from airflow.sdk.execution_time import context as execution_context
    from riir_airflow import _lowlevel

    context = get_current_context()
    replacement = _lowlevel.airflow_module_replacements()[
        "airflow.sdk.execution_time.context"
    ]
    assert execution_context is replacement
    assert type(context["conn"]) is replacement.ConnectionAccessor
    assert type(context["task_state_store"]) is replacement.TaskStateStoreAccessor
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
