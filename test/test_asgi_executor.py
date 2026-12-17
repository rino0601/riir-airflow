from airflow.executors.workloads import WorkloadType
from riir_airflow.executors.asgi_executor import AsgiExecutor


def test_executor_accepts_only_task_workloads_with_one_slot():
    executor = AsgiExecutor()
    assert executor.parallelism == 1
    assert executor.supported_workload_types == {WorkloadType.EXECUTE_TASK}
