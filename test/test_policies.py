import os
import subprocess
import sys
from importlib.metadata import distribution

import pytest


@pytest.fixture
def policy_plugin(tmp_path):
    (tmp_path / "policy_probe.py").write_text(
        """
from airflow.policies import hookimpl

@hookimpl
def dag_policy(dag):
    dag.tags.add("plugin")

@hookimpl
def task_policy(task):
    task.queue = "plugin"

@hookimpl
def task_instance_mutation_hook(task_instance):
    task_instance.plugin_called = True

@hookimpl
def get_airflow_context_vars(context):
    if isinstance(context, dict):
        return context.get("extra")
    if context.value:
        return {"PLUGIN_CONTEXT": context.value}

@hookimpl
def get_dagbag_import_timeout(dag_file_path):
    if dag_file_path == "plugin.py":
        return 17
"""
    )
    metadata = tmp_path / "policy_probe-1.0.dist-info"
    metadata.mkdir()
    (metadata / "METADATA").write_text("Name: policy-probe\nVersion: 1.0\n")
    (metadata / "entry_points.txt").write_text(
        "[airflow.policy]\npolicy-probe = policy_probe\n"
    )


def test_task_context_policy(policy_plugin, tmp_path, compat_runtime):
    python, _, env = compat_runtime
    subprocess.run(
        [
            python,
            "-c",
            """
from types import SimpleNamespace
from riir_airflow._bootstrap import activate
activate()
from airflow.sdk.execution_time.context import context_to_airflow_vars

context = {"task_instance": SimpleNamespace(task_id="load")}
assert context_to_airflow_vars(context) == {"airflow.ctx.task_id": "load"}
context["extra"] = {"region": "east", "task_id": "ignored"}
assert context_to_airflow_vars(context, in_env_var_format=True) == {
    "AIRFLOW_CTX_TASK_ID": "load", "AIRFLOW_CTX_REGION": "east",
}
""",
        ],
        cwd=tmp_path,
        env=env,
        check=True,
        timeout=60,
    )


@pytest.mark.parametrize("activate", [False, True], ids=["upstream", "riir"])
def test_cluster_policy_registration_and_application(tmp_path, activate, policy_plugin):
    (tmp_path / "airflow_local_settings.py").write_text(
        """
from airflow.exceptions import AirflowClusterPolicyViolation

__all__ = [
    "dag_policy", "task_policy", "task_instance_mutation_hook",
    "pod_mutation_hook", "get_dagbag_import_timeout",
]

def dag_policy(loaded_dag):
    loaded_dag.tags.add("local")

def task_policy(task):
    if task.task_id == "rejected":
        raise AirflowClusterPolicyViolation("rejected by cluster")
    task.queue = "local"

def task_instance_mutation_hook(task_instance, dag_run=None):
    task_instance.queue = dag_run.conf["queue"] if dag_run else "default"

def pod_mutation_hook(pod):
    pod.mutated = True

def get_dagbag_import_timeout(path):
    if path == "local.py":
        return 9
"""
    )
    for task_id in ("accepted", "rejected"):
        (tmp_path / f"{task_id}.py").write_text(
            f"""
from airflow.providers.standard.operators.empty import EmptyOperator
from airflow.sdk import DAG

with DAG("policy_{task_id}"):
    EmptyOperator(task_id="{task_id}")
"""
        )
    startup = (
        "from riir_airflow import _bootstrap\n_bootstrap.activate()"
        if activate
        else "import airflow"
    )
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            startup
            + """

import inspect
import sys
from pathlib import Path
from types import SimpleNamespace

from airflow import policies, settings
from airflow.dag_processing.dagbag import DagBag
from airflow.policies import hookimpl

assert policies.__all__ == ["hookimpl"]
assert policies.local_settings_hookspec.project_name == "airflow.policy"
assert hookimpl is policies.hookimpl
assert hookimpl.project_name == "airflow.policy"

for name, arguments in {
    "task_policy": ("task",),
    "dag_policy": ("dag",),
    "task_instance_mutation_hook": ("task_instance", "dag_run"),
    "pod_mutation_hook": ("pod",),
    "get_airflow_context_vars": ("context",),
    "get_dagbag_import_timeout": ("dag_file_path",),
}.items():
    spec = getattr(policies, name)
    assert tuple(inspect.signature(spec).parameters) == arguments
    assert spec(**dict.fromkeys(arguments)) is None

assert policies.DefaultPolicy.get_airflow_context_vars(context={}) == {}
assert policies.DefaultPolicy.get_dagbag_import_timeout(dag_file_path="test.py") == 23.0

directory = Path(sys.argv[1])
bag = DagBag(dag_folder=directory, collect_dags=False)
[dag] = bag.process_file(str(directory / "accepted.py"))
assert dag.tags == {"local", "plugin"}
assert dag.get_task("accepted").queue == "plugin"
rejected = str(directory / "rejected.py")
assert bag.process_file(rejected) == []
assert "rejected by cluster" in bag.import_errors[rejected]

instance = SimpleNamespace()
settings.task_instance_mutation_hook(instance)
assert instance.queue == "default"
assert instance.plugin_called
settings.task_instance_mutation_hook(
    instance, SimpleNamespace(conf={"queue": "from run"})
)
assert instance.queue == "from run"

pod = SimpleNamespace()
settings.pod_mutation_hook(pod)
assert pod.mutated
assert settings.get_airflow_context_vars(
    SimpleNamespace(value="from context")
) == {"PLUGIN_CONTEXT": "from context"}
assert settings.get_airflow_context_vars(SimpleNamespace(value=None)) == {}
assert settings.get_dagbag_import_timeout("local.py") == 9
assert settings.get_dagbag_import_timeout("plugin.py") == 17
assert settings.get_dagbag_import_timeout("default.py") == 23.0
""",
            str(tmp_path),
        ],
        env={
            **os.environ,
            "PYTHONPATH": str(tmp_path),
            "AIRFLOW_HOME": str(tmp_path),
            "AIRFLOW__CORE__DAGBAG_IMPORT_TIMEOUT": "23",
        },
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


def test_native_policy_module_supports_a_public_plugin_manager(tmp_path):
    source = distribution("apache-airflow-core").locate_file("airflow")
    # Airflow extends its namespace across sys.path, so expose the other
    # installed packages through the same isolated directory.
    for package in source.parent.iterdir():
        if package.name not in ("airflow", "__pycache__"):
            (tmp_path / package.name).symlink_to(package)
    target = tmp_path / "airflow"
    target.mkdir()
    for child in source.iterdir():
        if child.name not in ("policies.py", "__pycache__"):
            (target / child.name).symlink_to(child)

    result = subprocess.run(
        [
            sys.executable,
            "-c",
            """
import importlib
import importlib.machinery
import sys
from types import SimpleNamespace

import pluggy

sys.path.remove(sys.argv[1])

from riir_airflow import _bootstrap

_bootstrap.activate()
import airflow
from airflow import policies

assert policies is airflow.policies
assert policies is sys.modules["airflow.policies"]
assert policies is importlib.import_module("airflow.policies")
assert importlib.machinery.PathFinder.find_spec("airflow.policies", airflow.__path__) is None

pm = pluggy.PluginManager("airflow.policy")
pm.add_hookspecs(policies)
pm.register(policies.DefaultPolicy)

class Plugin:
    @staticmethod
    @policies.hookimpl
    def task_instance_mutation_hook(task_instance, dag_run):
        task_instance.plugin_run = dag_run

    @staticmethod
    @policies.hookimpl
    def get_dagbag_import_timeout(dag_file_path):
        if dag_file_path == "plugin.py":
            return 17

pm.register(Plugin)

def mutate(instance, run=None):
    instance.local_run = run

def timeout(path):
    if path == "local.py":
        return 0

assert policies.make_plugin_from_local_settings(
    pm,
    SimpleNamespace(task_instance_mutation_hook=mutate, get_dagbag_import_timeout=timeout),
    {"task_instance_mutation_hook", "get_dagbag_import_timeout"},
) == {"task_instance_mutation_hook", "get_dagbag_import_timeout"}

instance, run = SimpleNamespace(), object()
assert pm.hook.task_instance_mutation_hook(task_instance=instance, dag_run=run) == []
assert instance.local_run is instance.plugin_run is run
assert pm.hook.get_dagbag_import_timeout(dag_file_path="local.py") == 0
assert pm.hook.get_dagbag_import_timeout(dag_file_path="plugin.py") == 17
assert pm.hook.get_dagbag_import_timeout(dag_file_path="default.py") == 23.0
assert pm.hook.get_airflow_context_vars(context={}) == {}

""",
            str(distribution("apache-airflow-core").locate_file("")),
        ],
        env={
            **os.environ,
            "PYTHONPATH": str(tmp_path),
            "AIRFLOW_HOME": str(tmp_path),
            "AIRFLOW__CORE__DAGBAG_IMPORT_TIMEOUT": "23",
        },
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


@pytest.mark.parametrize("plugin", [False, True])
def test_local_bundle_policies(
    tmp_path, compat_runtime, migrated_db_factory, plugin, request
):
    import json
    import sqlite3
    from contextlib import closing

    python, _, env = compat_runtime
    env = env.copy()
    database = migrated_db_factory.prepare(tmp_path, env)
    config = tmp_path / "config"
    config.mkdir()
    if plugin:
        request.getfixturevalue("policy_plugin")
        env["PYTHONPATH"] = str(tmp_path)
    (config / "airflow_local_settings.py").write_text(
        ('__all__ = ["dag_policy", "task_policy"]\n' if plugin else "")
        + """
from airflow.exceptions import AirflowClusterPolicySkipDag, AirflowClusterPolicyViolation

def dag_policy(loaded_dag):
    if loaded_dag.dag_id == "skip":
        raise AirflowClusterPolicySkipDag()
    loaded_dag.tags.add("local")

def task_policy(task):
    if task.task_id == "reject":
        raise AirflowClusterPolicyViolation("rejected")
    task.queue = "local"
    task.retries = 7
"""
    )
    dags = tmp_path / "dags"
    dags.mkdir()
    for name in ("accept", "skip", "reject"):
        (dags / f"{name}.py").write_text(f"""
from airflow.sdk import DAG, BaseOperator
class Work(BaseOperator):
    def execute(self, context): pass
with DAG("{name}", schedule=None):
    Work(task_id="{name}")
""")
    subprocess.run(
        [python, "-m", "riir_airflow", "dag-processor"],
        cwd=tmp_path,
        env=dict(env, AIRFLOW_HOME=str(tmp_path), AIRFLOW__CORE__LOAD_EXAMPLES="False"),
        check=True,
        timeout=90,
    )
    with closing(sqlite3.connect(database)) as db:
        [(filename, error)] = db.execute(
            "SELECT filename, stacktrace FROM import_error"
        )
        assert filename == "reject.py" and "AirflowClusterPolicyViolation" in error
        [(dag_id, data)] = db.execute("SELECT dag_id, data FROM serialized_dag")
        assert dag_id == "accept"
        tags = {tag for (tag,) in db.execute("SELECT name FROM dag_tag")}
        assert tags == ({"local", "plugin"} if plugin else {"local"})
        task = json.loads(data)["dag"]["tasks"][0]["__var"]
        assert task["queue"] == ("plugin" if plugin else "local")
        assert task["retries"] == 7
