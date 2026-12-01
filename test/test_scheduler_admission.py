"""Exercise the scheduler entry point on a migrated Airflow database."""

import pytest

pytestmark = pytest.mark.differential


@pytest.mark.parametrize(
    ("dag", "probe"),
    [
        ("admission_probe.py", "python_module_entry_point"),
        ("schedule_probe.py", "scheduled_runs"),
    ],
)
def test_scheduler_module_admits_dag_run(admission_probe, dag, probe):
    admission_probe(
        [dag],
        probe,
        AIRFLOW__SCHEDULER__NUM_RUNS="1",
    )


def test_scheduler_executes_python_task_lifecycle(admission_probe):
    admission_probe(
        ["execution_probe.py"],
        "native_task_execution",
    )
