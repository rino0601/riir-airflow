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
