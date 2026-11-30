import json
import subprocess
import sys


def _child(code: str) -> dict:
    result = subprocess.run(
        [sys.executable, "-c", code],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    return json.loads(result.stdout.strip().splitlines()[-1])


def test_activation_registers_rust_modules_and_keeps_upstream_fallback():
    report = _child(
        """
import importlib
import json
import sys

from riir_airflow import _lowlevel
from riir_airflow._bootstrap import activate

from airflow.sdk import DagRunState
from airflow.utils.state import State

original_state_module = sys.modules["airflow.utils.state"]
original_exception = importlib.import_module("airflow.exceptions")
original_state_id = id(State)
original_dag_run_state_id = id(DagRunState)

state = _lowlevel.native_module("airflow.utils.state")
generated = _lowlevel.native_module("airflow.sdk.api.datamodels._generated")
state.State = State
generated.DagRunState = DagRunState

activate(
    {
        "airflow.utils.state": state,
        "airflow.sdk.api.datamodels._generated": generated,
    }
)

imported = importlib.import_module("airflow.utils.state")
sdk = sys.modules["airflow.sdk"]
from airflow.sdk import DagRunState as replaced_dag_run_state
from airflow.utils.state import State as replaced_state

second = _lowlevel.native_module("airflow.utils.state")
activate({"airflow.utils.state": second})

print(
    json.dumps(
        {
            "module_identity": imported is state
            and sys.modules["airflow.utils.state"] is state,
            "parent_identity": importlib.import_module("airflow.utils").state is state,
            "generated_parent_identity": importlib.import_module(
                "airflow.sdk.api.datamodels"
            )._generated
            is generated,
            "state_identity": replaced_state is state.State
            and id(replaced_state) == original_state_id,
            "lazy_cache_updated": vars(sdk).get("DagRunState") is generated.DagRunState,
            "lazy_identity": replaced_dag_run_state is generated.DagRunState
            and id(replaced_dag_run_state) == original_dag_run_state_id,
            "original_replaced": original_state_module is not state,
            "upstream_fallback": sys.modules["airflow.exceptions"] is original_exception,
            "idempotent": sys.modules["airflow.utils.state"] is state
            and sys.modules["airflow.utils.state"] is not second,
            "native_name": state.__name__ == "airflow.utils.state",
        }
    )
)
"""
    )
    assert all(report.values()), report


def test_plain_airflow_import_does_not_activate_riir():
    report = _child(
        """
import json
import sys

import airflow.sdk

riir_modules = [
    name for name in sys.modules if name.startswith("riir_airflow")
]
before = {
    name: id(module)
    for name, module in sys.modules.items()
    if name.startswith("airflow")
}

from riir_airflow._bootstrap import activate

activate()
after = {
    name: id(module)
    for name, module in sys.modules.items()
    if name.startswith("airflow")
}

print(
    json.dumps(
        {
            "riir_modules": riir_modules,
            "unchanged": before == after,
        }
    )
)
"""
    )
    assert report["riir_modules"] == []
    assert report["unchanged"]


def test_fresh_child_activation_precedes_airflow_import():
    report = _child(
        """
import json
import sys

from riir_airflow import _lowlevel
from riir_airflow._bootstrap import activate

module = _lowlevel.native_module("airflow.utils.state")
module.RIIR = True
activate({"airflow.utils.state": module})

import airflow.utils.state

print(
    json.dumps(
        {
            "registered": sys.modules["airflow.utils.state"] is module,
            "parent": airflow.utils.state is module,
            "marker": getattr(airflow.utils.state, "RIIR", False),
        }
    )
)
"""
    )
    assert all(report.values()), report
