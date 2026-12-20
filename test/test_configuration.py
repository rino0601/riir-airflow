import os
import subprocess
import sys

import pytest


@pytest.mark.parametrize("native", [False, True], ids=["stock", "riir"])
def test_dag_import_timeout_sources(tmp_path, native):
    config = tmp_path / "explicit.cfg"
    config.write_text("[core]\ndagbag_import_timeout = 17.5\n")
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW__")}
    env.update(
        PROBE_HOME=str(tmp_path),
        AIRFLOW_HOME="$PROBE_HOME",
        AIRFLOW_CONFIG="$AIRFLOW_HOME/explicit.cfg",
    )
    env["AIRFLOW__CORE__PARALLELISM"] = "1.2e1"
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            """
from configparser import NoSectionError
import os
import sys

if sys.argv[1] == "riir":
    from riir_airflow import _bootstrap
    _bootstrap.activate()

from airflow import settings
from airflow.configuration import AIRFLOW_CONFIG, AIRFLOW_HOME, conf
from airflow.exceptions import AirflowConfigException
from airflow.executors.base_executor import PARALLELISM

assert AIRFLOW_HOME == os.environ["PROBE_HOME"]
assert AIRFLOW_CONFIG == os.path.join(AIRFLOW_HOME, "explicit.cfg")
assert conf.get("core", "dags_folder") == os.path.join(AIRFLOW_HOME, "dags")
assert PARALLELISM == 12

def check(expected):
    assert float(conf.get("CORE", "DAGBAG_IMPORT_TIMEOUT", fallback="99")) == expected
    assert settings.get_dagbag_import_timeout("sample.py") == expected
    assert conf.getfloat("core", "dagbag_import_timeout") == expected

assert not conf.has_section("metrics")
assert conf.set(section="METRICS", option="Probe", value="written") is None
assert conf.get("metrics", "probe") == "written"
assert conf.remove_option("missing_probe", "probe") is None
try:
    conf.set("Missing_Probe", "probe", "value")
except NoSectionError as exc:
    assert exc.section == "missing_probe"
else:
    raise AssertionError("created an unknown section")
try:
    conf.set("metrics", "probe")
except TypeError as exc:
    assert str(exc) == "option values must be strings"
else:
    raise AssertionError("accepted a missing value")

check(17.5)
name = "AIRFLOW__CORE__DAGBAG_IMPORT_TIMEOUT"
os.environ["PROBE_TIMEOUT"] = "42.25"
os.environ[name] = "$PROBE_TIMEOUT"
check(42.25)
assert conf.set("CORE", "Dagbag_Import_Timeout", "9") is None
check(42.25)
os.environ[name] = ""
assert conf.get("core", "dagbag_import_timeout") == ""
try:
    settings.get_dagbag_import_timeout("sample.py")
except AirflowConfigException as exc:
    assert "DAGBAG_IMPORT_TIMEOUT" in str(exc)
else:
    raise AssertionError("empty environment override was ignored")
del os.environ[name]
check(9.0)
assert conf.remove_option("Core", "DAGBAG_IMPORT_TIMEOUT", remove_default=False) is None
check(30.0)
assert conf.remove_option("core", "dagbag_import_timeout") is None
assert conf.get("core", "dagbag_import_timeout", fallback=None) is None
assert conf.get("core", "dagbag_import_timeout", fallback="$PROBE_TIMEOUT") == "42.25"
for read in (lambda: conf.get("core", "dagbag_import_timeout"), lambda: settings.get_dagbag_import_timeout("sample.py")):
    try:
        read()
    except AirflowConfigException as exc:
        assert str(exc) == "section/key [core/dagbag_import_timeout] not found in config"
    else:
        raise AssertionError("removed default still visible")
""",
            "riir" if native else "stock",
        ],
        env=env,
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


@pytest.mark.parametrize("native", [False, True], ids=["stock", "riir"])
@pytest.mark.parametrize("source", ["environment", "file"])
def test_unit_test_configuration(tmp_path, native, source):
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env.update(HOME=str(tmp_path))
    home = tmp_path / "airflow"
    home.mkdir()
    config = home / "airflow.cfg"
    if source == "environment":
        env["AIRFLOW__CORE__UNIT_TEST_MODE"] = "true"
        config.write_text("invalid ini must be skipped")
    else:
        config.write_text("[core]\nunit_test_mode = True\ndagbag_import_timeout = 19\n")
    subprocess.run(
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
from airflow.configuration import AIRFLOW_CONFIG, AIRFLOW_HOME, conf

assert AIRFLOW_HOME == os.path.expanduser("~/airflow")
assert AIRFLOW_CONFIG == os.path.join(AIRFLOW_HOME, "airflow.cfg")
assert conf.getboolean("core", "unit_test_mode")
assert conf.getint("core", "killed_task_cleanup_time") == 5
assert conf.get("core", "dags_folder") == os.path.join(AIRFLOW_HOME, "dags")
assert settings.get_dagbag_import_timeout("sample.py") == 30.0
assert len(conf.get("core", "fernet_key")) == 44
""",
            "riir" if native else "stock",
        ],
        env=env,
        timeout=120,
        check=True,
    )


@pytest.mark.parametrize("native", [False, True], ids=["stock", "riir"])
def test_typed_configuration(tmp_path, native):
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env.update(AIRFLOW_HOME=str(tmp_path))
    subprocess.run(
        [
            sys.executable,
            "-c",
            """
import os
import sys

if sys.argv[1] == "riir":
    from riir_airflow import _bootstrap
    _bootstrap.activate()

from airflow.configuration import conf
from airflow.exceptions import AirflowConfigException

for value in (True, 1, " T ", "TrUe # comment"):
    assert conf.getboolean(section="Core", key="Probe", fallback=value) is True
for value in (False, 0, " f ", "FALSE#comment"):
    assert conf.getboolean("Core", "Probe", fallback=value) is False

assert conf.getint("Core", "Probe", fallback="1.2e1") == 12
assert conf.getint("Core", "Probe", fallback=str(2**100 + 1)) == 2**100 + 1
assert conf.getfloat(section="Core", key="Probe", fallback=3.25) == 3.25
conf.set("core", "probe", "7.0")
assert conf.getint("Core", "Probe", raw=True, fallback=3) == 7
os.environ["AIRFLOW__CORE__PROBE"] = "0"
assert conf.getboolean("Core", "Probe", fallback=True) is False
assert conf.getfloat("Core", "Probe") == 0.0
del os.environ["AIRFLOW__CORE__PROBE"]
conf.remove_option("core", "probe")

for read, kind, invalid in (
    (conf.getboolean, "bool", " YES # comment"),
    (conf.getint, "int", "1.5"),
    (conf.getint, "int", "inf"),
    (conf.getfloat, "float", ""),
):
    for options in ({}, {"fallback": None}, {"fallback": invalid}):
        try:
            read("Core", "Probe", suppress_warnings=True, lookup_from_deprecated=False, **options)
        except AirflowConfigException as exc:
            if not options:
                assert str(exc) == "section/key [core/probe] not found in config"
            elif options["fallback"] is None and kind != "bool":
                assert str(exc) == (
                    f'Failed to convert value None to {kind}. Please check "Probe" key in "Core" section is set.'
                )
            else:
                value = options["fallback"]
                if kind == "bool":
                    value = "none" if value is None else "yes"
                assert str(exc) == (
                    f'Failed to convert value to {kind}. Please check "Probe" key in "Core" section. '
                    f'Current value: "{value}".'
                )
        else:
            raise AssertionError((kind, options))
""",
            "riir" if native else "stock",
        ],
        env=env,
        timeout=120,
        check=True,
    )
