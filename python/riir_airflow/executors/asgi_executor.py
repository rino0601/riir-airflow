from airflow.executors.local_executor import LocalExecutor
from airflow.executors.workloads import WorkloadType


class AsgiExecutor(LocalExecutor):
    """Run Airflow task workloads through a single local worker."""

    supports_pickling: bool = False
    supports_multi_team: bool = False
    is_single_threaded: bool = True
    is_production: bool = False
    supported_workload_types = frozenset({WorkloadType.EXECUTE_TASK})

    def __init__(self):
        super().__init__(parallelism=1)
