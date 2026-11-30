import asyncio
import os
import sys

import pytest
from airflow.executors.workloads import WorkloadType
from airflow.models.taskinstancekey import TaskInstanceKey
from airflow.utils.state import TaskInstanceState
from riir_airflow.executors.asgi_executor import AsgiExecutor

KEY = TaskInstanceKey("dag", "task", "run", 1)


def test_executor_accepts_only_task_workloads_with_one_slot():
    executor = AsgiExecutor()
    assert executor.parallelism == 1
    assert executor.supported_workload_types == {WorkloadType.EXECUTE_TASK}


@pytest.mark.parametrize(
    ("command", "state"),
    [
        ([sys.executable, "-c", "raise SystemExit(0)"], TaskInstanceState.SUCCESS),
        ([sys.executable, "-c", "raise SystemExit(17)"], TaskInstanceState.FAILED),
        (None, TaskInstanceState.FAILED),
    ],
)
def test_synca_real_commands(command, state, tmp_path):
    executor = AsgiExecutor()
    executor.execute_async(KEY, command or [str(tmp_path / "missing")])
    asyncio.run(executor.synca())
    assert executor.get_event_buffer()[KEY][0] == state


def test_synca_preserves_child_process_context(monkeypatch, tmp_path, capfd):
    monkeypatch.chdir(tmp_path)
    monkeypatch.setenv("RIIR_EXECUTOR_PROBE", "inherited")
    executor = AsgiExecutor()
    with open(os.devnull) as descriptor:
        fd = descriptor.fileno()
        os.set_inheritable(fd, True)
        executor.execute_async(
            KEY,
            [
                sys.executable,
                "-c",
                """
import os, sys

try:
    os.fstat(int(sys.argv[1]))
except OSError as error:
    import errno
    assert error.errno == errno.EBADF, error
else:
    raise AssertionError("unexpected inherited descriptor")
print(os.getcwd())
print(os.environ["RIIR_EXECUTOR_PROBE"], file=sys.stderr)
print(sys.argv[2])
""",
                str(fd),
                "one argument with spaces",
            ],
        )
        asyncio.run(executor.synca())

    assert executor.get_event_buffer()[KEY][0] == TaskInstanceState.SUCCESS
    stdout, stderr = capfd.readouterr()
    assert str(tmp_path.resolve()) in stdout.splitlines()
    assert "one argument with spaces" in stdout.splitlines()
    assert stderr.strip() == "inherited"
