from airflow.sdk import DAG, task

with DAG("admission_probe", schedule=None, max_active_runs=1) as dag:

    @task
    def root():
        pass

    @task
    def left():
        pass

    @task
    def right():
        pass

    @task
    def leaf():
        pass

    start = root()
    first = left()
    second = right()
    finish = leaf()
    start >> first
    start >> second
    first >> finish
    second >> finish
