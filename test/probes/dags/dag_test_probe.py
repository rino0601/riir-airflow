import os
from datetime import UTC, datetime

if os.environ["DAG_TEST_NATIVE"] == "True":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

from airflow.sdk import DAG, get_current_context, task

reasons = []
results = []


def returned(context):
    results.append(context["ti"].xcom_pull(task_ids=context["task"].task_id))


def record(context):
    if (
        os.environ["DAG_TEST_NATIVE"] == "True"
        and context["dag"].dag_id == "manual_options"
    ):
        results.append(
            (context["ti"].task_id, context["dag_run"].state, context["logical_date"])
        )
    reasons.append(context["reason"])


with DAG(
    "manual_options",
    schedule=None,
    params={"message": "default"},
    on_success_callback=record,
) as dag:

    @task
    def omit():
        raise AssertionError("mark_success_pattern was ignored")

    @task(on_success_callback=returned)
    def verify():
        assert get_current_context()["dag_run"].conf["message"] == "hello"
        assert get_current_context()["params"]["message"] == "hello"
        return "checked"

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


def teardown_case(name, work_fails, fail_run):
    with DAG(
        name, schedule=None, on_success_callback=record, on_failure_callback=record
    ) as case:

        @task
        def step(should_fail):
            if should_fail:
                raise RuntimeError("expected step failure")

        setup = step.override(task_id="setup")(False).as_setup()
        work = step.override(task_id="work")(work_fails)
        cleanup = step.override(task_id="cleanup")(not work_fails).as_teardown(
            setups=setup, on_failure_fail_dagrun=fail_run
        )
        setup >> work >> cleanup
    return case


with DAG(
    "mapped_defaults", schedule=None, default_args={"owner": "team", "retries": 2}
) as mapped_defaults:

    @task(retries=0)
    def mapped_value(value):
        context = get_current_context()
        assert value == [10, 20][context["ti"].map_index]
        assert context["task"].owner == "team"
        return value

    mapped_value.expand(value=[10, 20])


executor_case = DAG("executor_callback", schedule=None, on_success_callback=record)
work_failure = teardown_case("work_failure", True, False)
ignored_failure = teardown_case("ignored_failure", False, False)
fatal_failure = teardown_case("fatal_failure", False, True)


if __name__ == "__main__":
    if os.environ["DAG_TEST_NATIVE"] == "True":
        # Change the URL after Airflow initializes its own absolute connection.
        key = "AIRFLOW__DATABASE__SQL_ALCHEMY_CONN"
        original = os.environ[key]
        for invalid in (
            "sqlite://",
            "sqlite:///:memory:",
            "sqlite:///%3Amemory%3A",
            "sqlite:///airflow.db?%75ri=YeS",
            "sqlite:///airflow.db?uri=%31",
            "postgresql:///airflow.db",
        ):
            os.environ[key] = invalid
            try:
                dag.test()
            except ValueError:
                pass
            else:
                raise AssertionError(invalid)
        os.environ[key] = "sqlite+pysqlite:///air%66low.db?uri=false"

    after = datetime(2026, 1, 2, tzinfo=UTC)
    result = dag.test(
        run_after=after,
        logical_date=None,
        run_conf={"message": "hello"},
        mark_success_pattern="omit",
    )
    assert result.state == "success"
    assert sorted(
        (ti.task_id, ti.try_number, ti.state) for ti in result.get_task_instances()
    ) == [
        ("omit", 1, "success"),
        ("retry_once", 2, "success"),
        ("verify", 1, "success"),
    ]
    assert result.logical_date is None
    assert result.run_after == after
    assert result.conf == {"message": "hello"}
    if os.environ["DAG_TEST_NATIVE"] == "True":
        assert results == ["checked", ("verify", "success", None)]
        os.environ[key] = original
    failed = failed_dag.test(logical_date=after)
    assert failed.state == "failed"
    assert failed.logical_date == after
    assert reasons == ["success", "task_failure"]

    for case, work_state, cleanup_state, outcome in (
        (work_failure, "failed", "success", "failed"),
        (ignored_failure, "success", "failed", "success"),
        (fatal_failure, "success", "failed", "failed"),
    ):
        reasons.clear()
        run = case.test(logical_date=after)
        assert {ti.task_id: ti.state for ti in run.get_task_instances()} == {
            "setup": "success",
            "work": work_state,
            "cleanup": cleanup_state,
        }
        assert run.state == outcome
        assert reasons == ["success" if outcome == "success" else "task_failure"]

    reasons.clear()
    assert executor_case.test(use_executor=True).state == "success"
    assert reasons == ["success"]

    mapped_run = mapped_defaults.test()
    assert mapped_run.state == "success"
    assert len(mapped_run.get_task_instances()) == 2
