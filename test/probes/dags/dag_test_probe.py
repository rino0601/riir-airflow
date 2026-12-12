import os
from datetime import UTC, datetime

if os.environ["DAG_TEST_NATIVE"] == "True":
    import riir_airflow.scheduler  # noqa: F401

from airflow.sdk import DAG, get_current_context, task

reasons = []


def record(context):
    reasons.append(context["reason"])


with DAG("manual_options", schedule=None, on_success_callback=record) as dag:

    @task
    def omit():
        raise AssertionError("mark_success_pattern was ignored")

    @task
    def verify():
        assert get_current_context()["dag_run"].conf["message"] == "hello"

    @task(retries=1, retry_delay=0)
    def retry_once():
        if get_current_context()["ti"].try_number == 1:
            raise RuntimeError("first try")

    omit() >> retry_once() >> verify()


with DAG("manual_failure", schedule=None, on_failure_callback=record) as failed_dag:

    @task
    def fail():
        raise RuntimeError("expected test failure")

    fail()


if __name__ == "__main__":
    after = datetime(2026, 1, 2, tzinfo=UTC)
    result = dag.test(
        run_after=after,
        logical_date=None,
        run_conf={"message": "hello"},
        mark_success_pattern="omit",
    )
    assert result.state == "success"
    assert result.logical_date is None
    assert result.run_after == after
    assert result.conf == {"message": "hello"}
    failed = failed_dag.test(logical_date=after)
    assert failed.state == "failed"
    assert failed.logical_date == after
    assert reasons == ["success", "task_failure"]
