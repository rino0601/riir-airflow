import os
import subprocess
import sys
from textwrap import dedent

import pytest


def _run(tmp_path, code, *args):
    result = subprocess.run(
        [sys.executable, "-c", dedent(code), *args],
        cwd=tmp_path,
        env={
            **os.environ,
            "AIRFLOW__CORE__LOAD_EXAMPLES": "false",
            "AIRFLOW__CORE__PLUGINS_FOLDER": str(tmp_path / "plugins"),
        },
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


@pytest.mark.parametrize("native", ["airflow", "riir"])
def test_listener_manager_contract(tmp_path, native, isolated_airflow):
    if native == "riir":
        isolated_airflow("_shared/listeners/spec")
        isolated_airflow("listeners/spec")
    _run(
        tmp_path,
        """
        import sys

        if sys.argv[1] == "riir":
            from riir_airflow import _bootstrap

            _bootstrap.activate()

        import pluggy
        from airflow.listeners import hookimpl, listener
        from airflow.listeners.listener import ListenerManager, get_listener_manager

        assert set(listener.__all__) == {"ListenerManager", "get_listener_manager"}
        assert ListenerManager is listener.ListenerManager
        assert sys.modules["airflow.listeners.listener"] is listener

        core = get_listener_manager()
        assert isinstance(core, ListenerManager)
        assert core is get_listener_manager()
        assert core.hook.on_starting(component=object()) == []
        assert core.hook.on_dag_run_success(dag_run=object(), msg="done") == []
        assert core.hook.on_task_instance_running(
            previous_state=None, task_instance=object()
        ) == []
        assert core.hook.on_asset_created(asset=object()) == []
        assert core.hook.on_new_dag_import_error(filename="dag.py", stacktrace="") == []

        class TaskListener:
            @hookimpl
            def on_task_instance_failed(self, previous_state, task_instance, error):
                return previous_state, task_instance, error

        core.add_listener(TaskListener())
        failure = ValueError()
        task = object()
        assert ("running", task, failure) in core.hook.on_task_instance_failed(
            previous_state="running", task_instance=task, error=failure
        )

        if sys.argv[1] == "riir":
            assert ListenerManager.__module__ == "airflow.listeners.listener"
        else:
            assert "riir_airflow" not in sys.modules

        hookspec = pluggy.HookspecMarker("airflow")

        class Spec:
            @hookspec
            def on_example(self, value):
                pass

        class InvalidListener:
            @hookimpl
            def on_example(self, unknown_argument):
                pass

        class Listener:
            @hookimpl
            def on_example(self, value):
                if value is None:
                    raise ValueError("listener failed")
                return value * 2

        registered = Listener()
        manager = ListenerManager()
        manager.add_hookspecs(spec_module=Spec)
        assert not manager.has_listeners
        try:
            manager.add_listener(InvalidListener())
        except pluggy.PluginValidationError:
            manager.clear()
        else:
            raise AssertionError("invalid hook signature accepted")

        manager.add_listener(listener=registered)
        manager.add_listener(listener=registered)
        assert manager.has_listeners
        assert manager.hook.on_example(value=21) == [42]
        try:
            manager.hook.on_example(value=None)
        except ValueError as error:
            assert str(error) == "listener failed"
        else:
            raise AssertionError("listener failure did not propagate")

        manager.clear()
        assert not manager.has_listeners
        assert manager.hook.on_example(value=21) == []
        manager.add_listener(registered)
        assert manager.hook.on_example(value=21) == [42]

        get_listener_manager.cache_clear()
        assert get_listener_manager() is not core
        """,
        native,
    )


def test_listener_manager_identity(tmp_path):
    _run(
        tmp_path,
        """
        from riir_airflow import _bootstrap

        _bootstrap.activate()
        from airflow.listeners import hookimpl, listener
        from airflow.listeners.listener import get_listener_manager

        class Listener:
            @hookimpl
            def on_starting(self, component):
                return component

        original = get_listener_manager()
        original.add_listener(Listener())

        from airflow.listeners import listener as active

        assert active is listener
        assert active.get_listener_manager is get_listener_manager
        assert active.get_listener_manager() is original
        assert original.hook.on_starting(component="scheduler") == ["scheduler"]
        """,
    )


def test_installed_listener(tmp_path, compat_runtime):
    python, _, env = compat_runtime
    dist = tmp_path / "listener_probe-1.0.dist-info"
    dist.mkdir()
    (dist / "METADATA").write_text("Name: listener-probe\nVersion: 1.0\n")
    (dist / "entry_points.txt").write_text(
        "[airflow.plugins]\nprobe = listener_probe:Plugin\n"
    )
    (tmp_path / "listener_probe.py").write_text("""
from airflow.listeners import hookimpl
from airflow.plugins_manager import AirflowPlugin

class Listener:
    @hookimpl
    def on_starting(self, component):
        return component

class Plugin(AirflowPlugin):
    name = "listener_probe"
    listeners = [Listener()]
""")
    subprocess.run(
        [
            python,
            "-c",
            dedent("""
                from riir_airflow import _bootstrap
                _bootstrap.activate()
                from airflow.listeners.listener import get_listener_manager
                manager = get_listener_manager()
                assert manager.has_listeners
                assert manager.hook.on_starting(component="probe") == ["probe"]
            """),
        ],
        cwd=tmp_path,
        env=dict(env, AIRFLOW_HOME=str(tmp_path)),
        check=True,
        timeout=60,
    )
