import os
import subprocess
import sys
from textwrap import dedent

import pytest


def _run(tmp_path, code, mode):
    result = subprocess.run(
        [sys.executable, "-c", dedent(code), mode],
        cwd=tmp_path,
        env={**os.environ, "AIRFLOW__CORE__PLUGINS_FOLDER": str(tmp_path / "plugins")},
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr


@pytest.mark.parametrize("mode", ["airflow", "riir"])
def test_notifier_callbacks_and_templating(tmp_path, mode):
    _run(
        tmp_path,
        """
        import asyncio
        import inspect
        import logging
        import sys

        if sys.argv[1] == "riir":
            from riir_airflow import _bootstrap

            _bootstrap.activate()

        from airflow import sdk
        from airflow.providers.smtp.notifications.smtp import SmtpNotifier
        from airflow.sdk import DAG, BaseNotifier
        from airflow.sdk.bases import notifier
        from airflow.sdk.bases.notifier import BaseNotifier as DirectNotifier
        from jinja2 import DictLoader, Environment

        assert BaseNotifier is DirectNotifier is notifier.BaseNotifier
        assert BaseNotifier.__module__ == "airflow.sdk.bases.notifier"
        assert inspect.iscoroutinefunction(BaseNotifier.async_notify)

        class FileNotifier(BaseNotifier):
            template_fields = ("message",)
            template_ext = (".jinja",)
            message = "message.jinja"

            def get_template_env(self, dag=None):
                if dag is not None:
                    return super().get_template_env(dag=dag)
                return Environment(loader=DictLoader({"message.jinja": "{{ value }}"}))

            def prepare_template(self):
                self.prepared = self.message

            def notify(self, context):
                self.received = context
                return "ignored"

        context = {"value": 42}
        callback = FileNotifier()
        assert callback.prepared == "{{ value }}"
        assert callback(context) is None
        assert callback.received is context
        assert context["message"] == "{{ value }}"
        assert callback.message == "42"

        explicit = FileNotifier()
        explicit.render_template_fields(
            context, Environment(finalize=lambda value: value * 2)
        )
        assert explicit.message == "84"

        class BlockingNotifier(BaseNotifier):
            template_fields = ("message",)
            message = "{{ task_list | length }}"

            def notify(self, context):
                self.received = context

        dag = DAG("native_values", render_template_as_native_obj=True)
        blocking = BlockingNotifier()
        blocking(dag, ["a", "b"], ["b"], ["task-instance"])
        assert blocking.received == {
            "dag": dag,
            "task_list": ["a", "b"],
            "blocking_task_list": ["b"],
            "blocking_tis": ["task-instance"],
            "message": "{{ task_list | length }}",
        }
        assert blocking.message == 2

        class AsyncNotifier(BaseNotifier):
            template_fields = ("message",)
            message = "{{ value }}"

            async def async_notify(self, context):
                self.received = context
                return await asyncio.to_thread(lambda: self.message)

        class ReplacingContextNotifier(AsyncNotifier):
            def render_template_fields(self, context, jinja_env=None):
                super().render_template_fields(context, jinja_env)
                self.context = {"value": "replacement"}

        async def check_async():
            context = {"value": "async"}
            callback = AsyncNotifier(context)
            assert await callback == "async"
            assert callback.received is context
            assert context["message"] == "{{ value }}"
            replacement = ReplacingContextNotifier({"value": "original"})
            assert await replacement == "original"
            assert replacement.received == {"value": "replacement"}
            try:
                await BaseNotifier()
            except NotImplementedError:
                pass
            else:
                raise AssertionError("missing async implementation did not fail")

        asyncio.run(check_async())

        class Capture(logging.Handler):
            def emit(self, record):
                messages.append(record.getMessage())

        class BrokenNotifier(BaseNotifier):
            log = logging.Logger("broken")
            failure = ValueError("cannot send")

            def notify(self, context):
                raise self.failure

            def async_notify(self, context):
                raise self.failure

        async def await_callback(callback):
            await callback

        messages = []
        broken = BrokenNotifier()
        broken.log.addHandler(Capture())
        for dispatch, mode in (
            (lambda: broken({}), "sync"),
            (lambda: asyncio.run(await_callback(broken)), "async"),
        ):
            try:
                dispatch()
            except ValueError as error:
                assert error is broken.failure
            else:
                raise AssertionError("notification failure did not propagate")
            assert messages[-1] == f"Failed to send notification ({mode}): cannot send"

        smtp = SmtpNotifier(to="alerts@example.com", subject="failed: {{ value }}")
        assert isinstance(smtp, BaseNotifier)
        smtp.render_template_fields({"value": "load_data"})
        assert smtp.subject == "failed: load_data"

        assert sdk.BaseNotifier is BaseNotifier
        assert sdk.DAG is DAG
        """,
        mode,
    )


def test_notifier_preserves_preloaded_provider_base(tmp_path):
    _run(
        tmp_path,
        """
        from airflow.providers.smtp.notifications.smtp import SmtpNotifier
        from airflow.sdk import BaseNotifier
        from airflow.sdk.bases import notifier

        class ProviderNotifier(BaseNotifier):
            def notify(self, context):
                context["sent"] = True

        from riir_airflow import _bootstrap

        _bootstrap.activate()
        from airflow.sdk import BaseNotifier as ActiveBase
        from airflow.sdk.bases import notifier as active

        assert active is notifier
        assert active.BaseNotifier is ActiveBase is BaseNotifier
        assert issubclass(SmtpNotifier, ActiveBase)
        callback = ProviderNotifier()
        assert isinstance(callback, ActiveBase)
        context = {}
        callback(context)
        assert context == {"sent": True}
        """,
        "preloaded",
    )
