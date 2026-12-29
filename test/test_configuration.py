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
from enum import Enum

if sys.argv[1] == "riir":
    from riir_airflow import _bootstrap
    _bootstrap.activate()

from airflow.configuration import conf
from airflow.exceptions import AirflowConfigException

from airflow.providers.standard.operators.empty import EmptyOperator
from airflow.sdk import DAG

for path, expected in (("airflow.sdk.DAG", DAG), ("airflow.providers.standard.operators.empty.EmptyOperator", EmptyOperator)):
    conf.set("core", "probe", path)
    assert conf.getimport("core", "probe") is expected
for path in ("invalid", "airflow.sdk.UnknownClass", "missing_package.Class"):
    conf.set("core", "probe", path)
    try:
        conf.getimport("core", "probe")
    except AirflowConfigException as error:
        assert path in str(error)
    else:
        raise AssertionError(path)
conf.remove_option("core", "probe")

for value in (True, 1, " T ", "TrUe # comment"):
    assert conf.getboolean(section="Core", key="Probe", fallback=value) is True
for value in (False, 0, " f ", "FALSE#comment"):
    assert conf.getboolean("Core", "Probe", fallback=value) is False

assert conf.getlist("Core", "Probe", fallback=None) is None
items = [" A ", "B"]
assert conf.getlist("Core", "Probe", fallback=items) is items
assert conf.getlist("Core", "Probe", fallback="") == []
assert conf.getlist("Core", "Probe", fallback="  ") == [""]
assert conf.getlist("Core", "Probe", fallback=", A # literal ,, B ,") == ["", "A # literal", "", "B", ""]
if sys.argv[1] == "riir":
    assert conf.getlist("Core", "Probe", delimiter="", fallback="ab") == ["", "a", "b", ""]

Choice = Enum("Choice", "A B")
assert conf.getenumlist("Core", "Probe", Choice) == []
conf.set("core", "probe", " B ::unknown:::: A :: B ")
assert conf.getenumlist("Core", "Probe", Choice, delimiter="::") == [Choice.B, Choice.A, Choice.B]
conf.remove_option("core", "probe")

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


def test_independent_configuration(tmp_path):
    import sysconfig
    from pathlib import Path

    # The top-level Airflow package extends its path across all site directories.
    # Give the child one site directory with the two upstream inputs absent.
    site = Path(sysconfig.get_path("purelib"))
    isolated = tmp_path / "site"
    split = {"airflow", "airflow/_shared", "airflow/_shared/configuration"}
    excluded = {"airflow/config_templates", "airflow/_shared/configuration/parser.py"}
    for folder in ["", *sorted(split)]:
        (isolated / folder).mkdir()
        for item in (site / folder).iterdir():
            relative = item.relative_to(site)
            if (
                relative.as_posix() not in split | excluded
                and item.name != "__pycache__"
            ):
                (isolated / relative).symlink_to(
                    item, target_is_directory=item.is_dir()
                )

    secrets = tmp_path / "configs.json"
    secrets.write_text('{"probe":"from-backend"}')
    (tmp_path / "airflow.cfg").write_text(
        "[team_a=core]\nparallelism = 11\nfernet_key = private\n"
        "[scheduler]\ndag_dir_list_interval = 8\n"
    )
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env.update(
        AIRFLOW_HOME=str(tmp_path),
        _AIRFLOW__AS_LIBRARY="1",
        AIRFLOW__SECRETS__BACKEND="airflow.secrets.local_filesystem.LocalFilesystemBackend",
        AIRFLOW__SECRETS__BACKEND_KWARGS='{"configs_file_path":"wrong.json"}',
        AIRFLOW__SECRETS__BACKEND_KWARG__CONFIGS_FILE_PATH=str(secrets),
        AIRFLOW__CORE__FERNET_KEY_SECRET="probe",
    )
    subprocess.run(
        [
            sys.executable,
            "-c",
            r"""
import os
import sys
sys.path[sys.path.index(sys.argv[1])] = sys.argv[2]
from riir_airflow import _bootstrap, _lowlevel

# Logging and Task SDK startup have separate dependencies on templates.
modules, _ = _lowlevel.airflow_module_replacements()
_bootstrap.activate({name: modules[name] for name in (
    "airflow.configuration", "airflow.exceptions"
)})
from airflow import configuration, settings
from airflow.configuration import AirflowConfigParser, conf, get_custom_secret_backend

assert conf is configuration.conf is settings.conf
assert conf.get("standard","venv_install_method") == "auto"
assert conf.get_from_provider_metadata_config_fallback_defaults("standard","venv_install_method") == "auto"
assert conf.get("kubernetes_executor","namespace") == "default"
assert conf.get_from_provider_cfg_config_fallback_defaults("kubernetes_executor","namespace") == "default"
with conf.make_sure_configuration_loaded(with_providers=False):
    assert not conf.has_option("standard","venv_install_method")
assert conf.has_option("standard","venv_install_method")
from io import StringIO
marker = object()
with conf.make_sure_configuration_loaded(with_providers=False):
    assert conf.get_default_value("standard", "venv_install_method", fallback=marker) is marker
    assert conf.get_default_value("kubernetes_executor", "namespace", fallback=marker) is marker
    assert "standard" not in conf.get_sections_including_defaults()
    assert "kubernetes_executor" not in conf.as_dict()
assert conf.get_default_value("standard", "venv_install_method", fallback=marker) == "auto"
assert conf.get_default_value("kubernetes_executor", "namespace", fallback=marker) == "default"
metadata = AirflowConfigParser()
with metadata.make_sure_configuration_loaded(with_providers=False):
    core = metadata.configuration_description
    assert "standard" not in core and "opensearch" not in core
merged = metadata.configuration_description
assert list(merged)[:len(core)] == list(core)
assert list(merged).index("standard") < list(merged).index("hive") < list(merged).index("celery")
assert merged["opensearch"]["options"]["password"] == {"default": "", "sensitive": True}
merged["standard"]["options"]["venv_install_method"]["default"] = "modified"
with metadata.make_sure_configuration_loaded(with_providers=False):
    assert metadata.configuration_description is core
    core["standard"] = {"description": "custom", "options": {"first": {"example": []}}}
    core["opensearch"] = {"options": {"password": {"default": None, "sensitive": False}}}
merged = metadata.configuration_description
assert merged["standard"]["description"] == "custom"
options = merged["standard"]["options"]
assert list(options) == ["first", "venv_install_method"]
assert options["venv_install_method"]["default"] == "auto"
options["first"]["example"].append(1)
assert core["standard"]["options"] == {"first": {"example": []}}
assert merged["opensearch"]["options"]["password"] == {"default": None, "sensitive": False}
with metadata.make_sure_configuration_loaded(with_providers=False):
    core["standard"]["options"]["venv_install_method"] = {"default": ""}
    core["opensearch"]["options"]["password"] = {"sensitive": False}
merged = metadata.configuration_description
assert merged["standard"]["options"]["venv_install_method"] == {"default": ""}
assert merged["opensearch"]["options"]["password"] == {"default": "", "sensitive": False}
priority = AirflowConfigParser("[standard]\nvenv_install_method=\n[kubernetes_executor]\nnamespace=custom")
assert priority.get_default_value("standard", "venv_install_method", fallback=marker) == ""
assert priority.getsection("kubernetes_executor")["namespace"] == "custom"
export = priority.as_dict(display_source=True)
assert export["standard"]["venv_install_method"] == ("", "default")
assert export["kubernetes_executor"]["namespace"] == ("custom", "default")
priority.read_string("[kubernetes_executor]\nnamespace=explicit")
assert priority.get_sections_including_defaults().count("kubernetes_executor") == 1
assert priority.get_options_including_defaults("kubernetes_executor").count("namespace") == 1
output = StringIO()
priority.write(output, section="kubernetes_executor", only_defaults=True, show_values=True)
assert output.getvalue().splitlines().count("namespace = custom") == 1
ini = AirflowConfigParser()
ini.read_string("[sample]\nmessage = first\n    second")
with ini.make_sure_configuration_loaded(with_providers=False):
    ini.configuration_description["sample"] = {
        "description": "A\nB",
        "options": {"message": {"description": "Text", "example": "one\ntwo"}},
    }
sample = dict(section="sample", include_providers=False)
output = StringIO()
ini.write(output, show_values=True, **sample)
assert output.getvalue() == (
    "# A\n# B\n[sample]\n# Text\n# one\n# two\n# Variable: AIRFLOW__SAMPLE__MESSAGE\n"
    "# Source: airflow.cfg\nmessage = first\n    second\n\n"
), output.getvalue()
compact = dict(**sample, include_sources=False, include_env_vars=False,
               include_examples=False, include_descriptions=False, extra_spacing=False)
output = StringIO()
ini.write(output, **compact)
assert output.getvalue() == "[sample]\n# message = \n"
output = StringIO()
ini.write(output, show_values=True, comment_out_everything=True, **compact)
assert output.getvalue() == "[sample]\n# message = first\n# second\n"

class Interrupted(StringIO):
    def write(self, text):
        if text == "# two\n":
            raise OSError("interrupted")
        return super().write(text)

output = Interrupted()
try:
    ini.write(output, **sample)
except OSError as error:
    assert str(error) == "interrupted"
else:
    raise AssertionError("write error swallowed")
assert output.getvalue() == "# A\n# B\n[sample]\n# Text\n# one\n"
assert "standard" in ini.configuration_description
assert conf.getint("core","parallelism",team_name="team_a") == 11
os.environ["AIRFLOW__TEAM_A___CORE__PARALLELISM"]="23"
assert conf.getsection("core",team_name="team_a")["parallelism"] == 23
sections = AirflowConfigParser("[empty]\n[ordered]\nfirst=1\nsecond=2")
sections.read_string("[ordered]\nsecond=3.5\nflag_cmd=True\n[blue=core]\nfernet_key_cmd=literal")
assert sections.getsection("empty") == {}
assert sections.getsection("empty", team_name="blue") is None
os.environ["AIRFLOW__ORDERED__FIRST"] = "42"
os.environ["AIRFLOW__ORDERED__LAST"] = "text"
assert list(sections.getsection("ordered").items()) == [
    ("first", 42), ("second", 3.5), ("flag_cmd", True), ("last", "text")
]
assert sections.getsection("core", team_name="blue") == {"fernet_key_cmd": "literal"}
os.environ["AIRFLOW__BLUE___CORE__FERNET_KEY_CMD"] = "printf resolved"
assert sections.getsection("core", team_name="blue") == {"fernet_key": "resolved"}
assert conf.getsection("probe") is None
os.environ["AIRFLOW__PROBE__VALUE"]="23"
os.environ["AIRFLOW__TEAM_A___PROBE__VALUE"]="31"
assert conf.getsection("probe") == {"value": 23}
assert conf.getsection("probe", team_name="team_a") == {"value": 31}
os.environ["PROBE_ROOT"] = "/data"
os.environ["AIRFLOW__A___B___MY_SECTION__PATH__NAME"] = "$PROBE_ROOT/file"
assert conf.get("My.Section", "Path__Name", team_name="a___b") == "/data/file"
os.environ["AIRFLOW__PROBE___FLAG"] = "yes"
os.environ["AIRFLOW__Mixed__Case"] = "export"
os.environ["AIRFLOW__INCOMPLETE"] = "ignored"
export = conf.as_dict(display_source=True)
assert export["a___b=my_section"]["path__name"] == ("/data/file", "env var")
assert export["probe"]["_flag"] == ("yes", "env var")
assert export["mixed"]["case"] == ("export", "env var")
assert "incomplete" not in export

assert conf.getint("dag_processor","refresh_interval") == 8
conf.set("dag_processor","refresh_interval","13")
assert conf.getint("scheduler","dag_dir_list_interval") == 13
import warnings
os.environ["AIRFLOW__SCHEDULER__DAG_DIR_LIST_INTERVAL"] = "17"
with warnings.catch_warnings(record=True) as caught:
    warnings.simplefilter("always", FutureWarning)
    assert conf.getint("dag_processor", "refresh_interval") == 17
    assert sum(w.category is FutureWarning for w in caught) == 1
    os.environ["AIRFLOW__DAG_PROCESSOR__REFRESH_INTERVAL"] = "19"
    assert conf.getint("dag_processor", "refresh_interval") == 19
    assert sum(w.category is FutureWarning for w in caught) == 1
del os.environ["AIRFLOW__SCHEDULER__DAG_DIR_LIST_INTERVAL"]
del os.environ["AIRFLOW__DAG_PROCESSOR__REFRESH_INTERVAL"]
assert get_custom_secret_backend(worker_mode=True).get_config("probe") == "from-backend"
assert conf.get("core","fernet_key") == "from-backend"
os.environ["AIRFLOW__CORE__FERNET_KEY_CMD"]="printf from-command"
assert conf.get("core","fernet_key") == "from-command"
os.environ["AIRFLOW__CORE__FERNET_KEY"]="from-env"
assert conf.get("core","fernet_key") == "from-env"
os.environ["AIRFLOW__TEAM_A___CORE__FERNET_KEY"]="from-team"
assert conf.get("core","fernet_key",team_name="team_a") == "from-team"
for flag in ("include_env", "include_cmds", "include_secret"):
    try:
        conf.as_dict(**{flag: False})
    except ValueError as exc:
        assert str(exc) == "If display_sensitive is false, then include_env, include_cmds, include_secret must all be set as True"
    else:
        raise AssertionError(flag)
os.environ["AIRFLOW__CORE__FERNET_KEY"] = "50%"
assert conf.as_dict(raw=True, display_source=True)["core"]["fernet_key"] == ("< hidden >", "env var")
assert conf.as_dict(raw=True, display_sensitive=True)["core"]["fernet_key"] == "50%%"
os.environ["AIRFLOW__CORE__FERNET_KEY"] = "from-env"
view = conf.as_dict()
assert view["team_a=core"]["fernet_key"] == "< hidden >"
assert view["core"]["fernet_key"] == "< hidden >"
assert "from-team" not in str(view)
assert view["secrets"]["backend_kwarg__configs_file_path"] == "< hidden >"
assert conf.is_sensitive_option("TEAM_A___CORE", "FERNET_KEY_CMD")
assert conf.is_sensitive_option("team_a=workers", "secrets_backend_kwarg__token")
assert not conf.is_sensitive_option("workers", "backend_kwarg__token")
assert not conf.is_sensitive_option("core", "parallelism_secret")
assert conf.is_sensitive_option("core", "sql_alchemy_conn_secret")
output = StringIO()
conf.write(output, section="core", show_values=True, hide_sensitive=True)
assert "fernet_key = < hidden >" in output.getvalue().splitlines()
assert "from-env" not in output.getvalue()
from airflow._shared.secrets_masker import redact
conf.mask_secrets()
assert redact("value from-env") == "value ***"
assert "team_a" not in view
assert view["team_a=core"]["parallelism"] == "23"
assert view["team_a=probe"]["value"] == "31"
team = conf.as_dict(display_sensitive=True, display_source=True)["team_a=core"]
assert team["fernet_key"] == ("from-team", "env var")
assert team["parallelism"] == ("23", "env var")
del os.environ["AIRFLOW__TEAM_A___CORE__FERNET_KEY"]
os.environ["AIRFLOW__TEAM_A___CORE__FERNET_KEY_SECRET"]="probe"
assert conf.getsection("core", team_name="team_a") == {"parallelism": 23, "fernet_key": "from-backend"}
assert conf.as_dict(display_sensitive=True)["team_a=core"]["fernet_key"] == "from-backend"
assert conf.as_dict()["team_a=core"]["fernet_key"] == "< hidden >"
del os.environ["AIRFLOW__CORE__FERNET_KEY_CMD"]
del os.environ["AIRFLOW__CORE__FERNET_KEY_SECRET"]
conf.set("core", "fernet_key_cmd", "false")
conf.set("core", "fernet_key_secret", "probe")
def exported():
    return conf.as_dict(display_sensitive=True, display_source=True)["core"]["fernet_key"]
assert conf.get("core", "fernet_key") == "from-env"
assert conf.as_dict(display_sensitive=True, display_source=True, include_env=False, include_cmds=False)["core"]["fernet_key"] == ("from-backend", "secret")
assert exported() == ("from-env", "env var")
del os.environ["AIRFLOW__CORE__FERNET_KEY"]
conf.set("core", "fernet_key", "direct")
assert exported() == ("direct", "airflow.cfg")
conf.remove_option("core", "fernet_key", remove_default=False)
from airflow.exceptions import AirflowConfigException
try:
    conf.get("core", "fernet_key")
except AirflowConfigException as error:
    assert str(error) == "Cannot execute command for [core] fernet_key"
else:
    raise AssertionError("failed command did not raise")
conf.set("core", "fernet_key_cmd", "printf from-file")
assert exported() == ("from-file", "cmd")
conf.remove_option("core", "fernet_key_cmd")
assert exported() == ("from-backend", "secret")
other = AirflowConfigParser("[core]\nparallelism=42")
other.deprecated_sections = {"core": ("legacy", "3.0")}
assert other.is_sensitive_option("legacy", "fernet_key_secret")
assert not other.is_sensitive_option("legacy", "sql_alchemy_conn")
assert other.getint("core","parallelism") == 42
assert other.get_default_value("core","dags_folder") == os.path.join(os.environ["AIRFLOW_HOME"],"dags")
other.load_test_config()
assert other.getint("core","killed_task_cleanup_time") == 5

import sqlite3
from unittest.mock import patch
from airflow.exceptions import AirflowConfigException

database = "AIRFLOW__DATABASE__SQL_ALCHEMY_CONN"
legacy = "AIRFLOW__CORE__SQL_ALCHEMY_CONN"
weight = "AIRFLOW__CORE__DEFAULT_TASK_WEIGHT_RULE"
level = "AIRFLOW__LOGGING__LOGGING_LEVEL"
executor = "AIRFLOW__CORE__EXECUTOR"
os.environ.update({
    database: "sqlite+pysqlite:///db",
    weight: "invalid",
    level: "debug",
    executor: "SequentialExecutor",
})

def rejected(message):
    try:
        conf.validate()
    except AirflowConfigException as exc:
        assert str(exc) == message, str(exc)
    else:
        raise AssertionError(message)
    assert os.environ[executor] == "SequentialExecutor"

with patch.object(sqlite3, "sqlite_version_info", (3, 14, 9)):
    rejected("error: SQLite C library too old (< 3.15.0).")
with patch.object(sqlite3, "sqlite_version_info", (3, 15, 0)):
    rejected("`[core] default_task_weight_rule` should not be 'invalid'. Possible values: absolute, downstream, upstream.")
os.environ[weight] = ""
rejected("`[logging] logging_level` should not be 'debug'. Possible values: CRITICAL, FATAL, ERROR, WARN, WARNING, INFO, DEBUG.")
os.environ[level] = "DEBUG"
suffix = "host/db?redirect=https://example.org"
for scheme, spec, driver in [
    ("postgres", None, "psycopg2"),
    ("postgres+psycopg2", object(), "psycopg"),
    ("postgresql", object(), "psycopg"),
]:
    original = f"{scheme}://{suffix}"
    os.environ[database] = original
    os.environ[legacy] = "old"
    with patch("importlib.util.find_spec", return_value=spec):
        assert conf.validate() is None
    assert os.environ[executor] == "LocalExecutor"
    assert os.environ[database] == f"postgresql+{driver}://{suffix}"
    assert legacy not in os.environ
    assert conf.upgraded_values["database", "sql_alchemy_conn"] == original
for original in ["postgresql+psycopg2://host/db", "postgres:db"]:
    os.environ[database] = original
    os.environ[legacy] = "old"
    conf.validate()
    assert os.environ[database] == original
    assert os.environ[legacy] == "old"
""",
            str(site),
            str(isolated),
        ],
        env=env,
        timeout=120,
        check=True,
    )


@pytest.mark.parametrize("native", [False, True], ids=["stock", "riir"])
def test_configuration_renames(tmp_path, native):
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env.update(AIRFLOW_HOME=str(tmp_path))
    subprocess.run(
        [
            sys.executable,
            "-c",
            """
import os
import sys
import warnings

native = sys.argv[1] == "riir"
if native:
    from riir_airflow import _bootstrap
    _bootstrap.activate()

from airflow.configuration import conf

conf.deprecated_sections = {"current": ("legacy", "3.0")}
conf.deprecated_options = {
    ("another", "option"): ("legacy", "probe", "3.0"),
    ("current", "probe"): ("other", "old", "3.0"),
    ("new", "key"): ("old", "key", "3.0"),
}
conf.inversed_deprecated_sections = {"legacy": "current"}
conf.inversed_deprecated_options = {
    ("legacy", "probe"): ("another", "option"),
    ("old", "key"): ("new", "key"),
}

def check(section, key, expected, category=None, **kwargs):
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        assert conf.get(section, key, fallback="fallback", **kwargs) == expected
        if native:
            assert [w.category for w in caught] == ([category] if category else []), caught

check("OLD", "KEY", "fallback", FutureWarning)
check("new", "key", "fallback")
os.environ["AIRFLOW__OLD__KEY"] = "previous"
check("old", "key", "previous", FutureWarning)
check("new", "key", "previous", FutureWarning)
check("new", "key", "previous", suppress_warnings=True)
check("new", "key", "fallback", lookup_from_deprecated=False)
os.environ["AIRFLOW__NEW__KEY"] = "current"
check("new", "key", "current")
check("old", "key", "current", FutureWarning)
os.environ["AIRFLOW__ANOTHER__OPTION"] = "wrong"
os.environ["AIRFLOW__OTHER__OLD"] = "wrong"
os.environ["AIRFLOW__LEGACY__PROBE"] = "section"
check("current", "probe", "section", FutureWarning)
os.environ["AIRFLOW__CURRENT__PROBE"] = "winner"
check("legacy", "probe", "winner", FutureWarning)
# An unusable lower-priority alias must never be decoded.
conf.inversed_deprecated_options[("legacy", "probe")] = ()
conf.deprecated_options[("current", "probe")] = ()
check("legacy", "probe", "winner", FutureWarning)
check("current", "probe", "winner")
""",
            "riir" if native else "stock",
        ],
        env=env,
        timeout=120,
        check=True,
    )


@pytest.mark.parametrize("native", [False, True], ids=["stock", "riir"])
def test_sdk_configuration(tmp_path, native):
    secrets = tmp_path / "configs.json"
    secrets.write_text('{"probe":"worker-value"}')
    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRFLOW")}
    env.update(
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__WORKERS__SECRETS_BACKEND="airflow.secrets.local_filesystem.LocalFilesystemBackend",
        AIRFLOW__WORKERS__SECRETS_BACKEND_KWARG__CONFIGS_FILE_PATH=str(secrets),
        AIRFLOW__CORE__FERNET_KEY_SECRET="probe",
        AIRFLOW__SCHEDULER__DAG_DIR_LIST_INTERVAL="8",
    )
    subprocess.run(
        [
            sys.executable,
            "-c",
            r"""
import sys
if sys.argv[1] == "riir":
    from riir_airflow import _bootstrap
    _bootstrap.activate()

from airflow.sdk import configuration as sdk
from airflow.sdk.exceptions import AirflowConfigException

assert sdk.conf.get("standard", "venv_install_method") == "auto"
assert sdk.conf.getint("dag_processor", "refresh_interval") == 8
assert sdk.conf.get("core", "fernet_key") == "worker-value"
assert sdk.get_custom_secret_backend(worker_mode=True).get_config("probe") == "worker-value"
first = sdk.ensure_secrets_loaded([])
assert first[0].get_config("probe") == "worker-value"
assert sdk.ensure_secrets_loaded([]) is first
sdk.clear_secrets_backends_cache()
assert sdk.ensure_secrets_loaded([]) is not first
other = sdk.AirflowSDKConfigParser("[custom]\nflag = invalid")
try:
    other.getboolean("custom", "flag")
except AirflowConfigException:
    pass
else:
    raise AssertionError("invalid boolean accepted")
other.load_test_config()
assert other.getint("core", "killed_task_cleanup_time") == 5
assert other.get("core", "fernet_key", raw=True) == "worker-value"
""",
            "riir" if native else "stock",
        ],
        env=env,
        timeout=120,
        check=True,
    )


def test_lazy_core_backend(tmp_path):
    (tmp_path / "probe_backend.py").write_text(
        """
from airflow.configuration import conf
from airflow.secrets.base_secrets import BaseSecretsBackend

class Backend(BaseSecretsBackend):
    def __init__(self):
        super().__init__()
        self.config = conf
"""
    )
    subprocess.run(
        [
            sys.executable,
            "-c",
            """
import sys
from riir_airflow import _bootstrap

_bootstrap.activate()
from airflow import configuration
from airflow.sdk.execution_time import xcom

assert "probe_backend" not in sys.modules
backends = configuration.ensure_secrets_loaded()
assert backends is configuration.secrets_backend_list
assert backends is configuration.ensure_secrets_loaded()
assert backends[0].config is configuration.conf
""",
        ],
        cwd=tmp_path,
        env={
            **os.environ,
            "AIRFLOW_HOME": str(tmp_path),
            "_AIRFLOW__AS_LIBRARY": "1",
            "AIRFLOW__SECRETS__BACKEND": "probe_backend.Backend",
        },
        check=True,
        timeout=90,
    )
