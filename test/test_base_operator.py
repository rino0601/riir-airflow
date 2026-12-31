import os
import subprocess
import sys
from importlib.metadata import distribution
from pathlib import Path

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir", "without-timezone"])
def test_base_operator(tmp_path, mode):
    probe = Path(__file__).with_name("probes") / "base_operator.py"
    env = {
        **os.environ,
        "AIRFLOW_HOME": str(tmp_path),
        "AIRFLOW__CORE__DEFAULT_TIMEZONE": "Asia/Seoul",
        "AIRFLOW__SCHEDULER__IGNORE_FIRST_DEPENDS_ON_PAST_BY_DEFAULT": "True",
    }
    if mode in ("riir", "without-timezone"):
        # Remove one installed SDK module at a time.
        source = distribution("apache-airflow-task-sdk").locate_file("airflow")
        target = tmp_path / "airflow"
        path = (
            ("sdk", "bases", "operator.py")
            if mode == "riir"
            else ("sdk", "timezone.py")
        )
        for excluded in path:
            target.mkdir()
            for child in source.iterdir():
                if child.name not in (excluded, "__pycache__"):
                    (target / child.name).symlink_to(child)
            source = source / excluded
            target = target / excluded
        env["PYTHONPATH"] = str(tmp_path)
    subprocess.run(
        [sys.executable, str(probe), mode],
        env=env,
        check=True,
        timeout=60,
    )


def test_operator_resources(tmp_path, compat_runtime):
    python, _, env = compat_runtime
    subprocess.run(
        [
            python,
            "-I",
            "-c",
            """
from copy import deepcopy
import pickle
from riir_airflow._bootstrap import activate

activate()
from airflow.sdk import DAG, BaseOperator

with DAG("capacity", schedule=None) as dag:
    BaseOperator(task_id="plain")
    BaseOperator(task_id="batch", resources={"cpus": 0.5, "ram": None, "disk": 0})
assert dag.get_task("plain").resources is None
task = dag.get_task("batch")
request = task.resources
assert request.to_dict() == {
    "cpus": {"name": "CPU", "units_str": "core(s)", "qty": 0.5},
    "ram": {"name": "RAM", "units_str": "MB", "qty": 2048},
    "disk": {"name": "Disk", "units_str": "MB", "qty": 0},
    "gpus": {"name": "GPU", "units_str": "gpu(s)", "qty": 0},
}
assert deepcopy(request) == request
assert pickle.loads(pickle.dumps(request)) == request
task.resources = request
assert task.resources is request
try:
    task.resources = {"gpus": -1}
except ValueError:
    assert task.resources is request
else:
    raise AssertionError("negative GPU request accepted")
task.resources = {}
assert task.resources.cpus.qty == 1
""",
        ],
        env={
            **env,
            "AIRFLOW_HOME": str(tmp_path),
            "AIRFLOW__OPERATORS__DEFAULT_RAM": "2048",
        },
        check=True,
        timeout=60,
    )


def test_partial_mapping_validation(tmp_path, compat_runtime):
    python, _, env = compat_runtime
    subprocess.run(
        [
            python,
            "-I",
            "-c",
            """
from riir_airflow._bootstrap import activate
activate()
from airflow.sdk import BaseOperator

class Load(BaseOperator):
    def __init__(self, *, item, **kwargs):
        super().__init__(**kwargs)

load = Load.partial(task_id="load")
bound = Load.partial(task_id="bound", item=1)
try:
    bound.expand(item=[2])
except TypeError:
    pass
else:
    raise AssertionError("duplicate item")
for kwargs, error in [({"item": "abc"}, ValueError), ({"unknown": [1]}, TypeError)]:
    try:
        load.expand(**kwargs)
    except error:
        pass
    else:
        raise AssertionError(kwargs)
""",
        ],
        cwd=tmp_path,
        env=env,
        check=True,
        timeout=60,
    )
