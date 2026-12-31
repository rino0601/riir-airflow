import subprocess

import pytest


@pytest.mark.parametrize("custom", [False, True])
def test_sdk_masking_after_activation(tmp_path, compat_runtime, custom):
    python, _, env = compat_runtime
    if custom:
        (tmp_path / "probe_adapter.py").write_text(
            """
from pathlib import Path
from airflow.sdk.log import mask_secret, redact

Path("imported").touch()

def adapt(secret):
    return secret.upper()
"""
        )
        env = dict(env, AIRFLOW__LOGGING__SECRET_MASK_ADAPTER="probe_adapter.adapt")
    subprocess.run(
        [
            python,
            "-c",
            """
from pathlib import Path
import sys
from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow.sdk.log import mask_secret, redact

assert not Path("imported").exists()
mask_secret("example374")
assert redact("example374") == "***"
assert redact("EXAMPLE374") == sys.argv[1]
""",
            "***" if custom else "EXAMPLE374",
        ],
        cwd=tmp_path,
        env=env,
        check=True,
        timeout=30,
    )


@pytest.mark.parametrize(
    "module", ["airflow.configuration", "airflow.sdk.configuration"]
)
def test_config_masks_backend_secrets(tmp_path, compat_runtime, module):
    python, _, env = compat_runtime
    subprocess.run(
        [
            python,
            "-c",
            """
import sys
from importlib import import_module
from riir_airflow import _bootstrap

_bootstrap.activate()
conf = import_module(sys.argv[1]).conf
from airflow.sdk.log import redact

conf.mask_secrets()
assert redact("backend-secret and worker-secret") == "*** and ***"
""",
            module,
        ],
        cwd=tmp_path,
        env=dict(
            env,
            AIRFLOW__SECRETS__BACKEND_KWARG__TOKEN="backend-secret",
            AIRFLOW__WORKERS__SECRETS_BACKEND_KWARG__TOKEN="worker-secret",
        ),
        check=True,
        timeout=30,
    )
