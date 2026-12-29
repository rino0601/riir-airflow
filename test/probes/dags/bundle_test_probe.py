import os

if os.environ["DAG_TEST_NATIVE"] == "True":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

from airflow.sdk import DAG, task

with DAG("bundle_target", schedule=None) as dag:

    @task
    def run():
        return 42

    run()

sibling = DAG("bundle_sibling", schedule=None)

if __name__ == "__main__":
    options = {}
    if date := os.getenv("BUNDLE_TEST_DATE"):
        from datetime import UTC, datetime

        options = {
            "logical_date": None if date == "none" else datetime.fromisoformat(date),
            "run_after": datetime(2026, 1, 2, tzinfo=UTC),
            "run_conf": {"message": "hello"},
        }
    assert dag.test(**options).state == "success"
