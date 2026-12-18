import os
import subprocess
import sys

import pytest


@pytest.mark.parametrize("native", [False, True], ids=["stock", "riir"])
def test_dag_import_timeout_sources(tmp_path, native):
    config = tmp_path / "airflow.cfg"
    config.write_text("[core]\ndagbag_import_timeout = 17.5\n")
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW__")}
    env.update(AIRFLOW_HOME=str(tmp_path), AIRFLOW_CONFIG=str(config))
    env["AIRFLOW__CORE__PARALLELISM"] = "1.2e1"
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            """
import os
import sys

if sys.argv[1] == "riir":
    from riir_airflow import _bootstrap
    _bootstrap.activate()

from airflow import settings
from airflow.configuration import conf
from airflow.exceptions import AirflowConfigException
from airflow.executors.base_executor import PARALLELISM

assert PARALLELISM == 12

def check(expected):
    assert settings.get_dagbag_import_timeout("sample.py") == expected
    assert conf.getfloat("core", "dagbag_import_timeout") == expected

check(17.5)
name = "AIRFLOW__CORE__DAGBAG_IMPORT_TIMEOUT"
os.environ["PROBE_TIMEOUT"] = "42.25"
os.environ[name] = "$PROBE_TIMEOUT"
check(42.25)
conf.set("core", "dagbag_import_timeout", "9")
check(42.25)
os.environ[name] = ""
try:
    settings.get_dagbag_import_timeout("sample.py")
except AirflowConfigException as exc:
    assert "DAGBAG_IMPORT_TIMEOUT" in str(exc)
else:
    raise AssertionError("empty environment override was ignored")
del os.environ[name]
check(9.0)
conf.remove_option("core", "dagbag_import_timeout", remove_default=False)
check(30.0)
""",
            "riir" if native else "stock",
        ],
        env=env,
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
