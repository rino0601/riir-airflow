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
    assert dag.test().state == "success"
