import subprocess
import sys
from textwrap import dedent

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir"])
def test_core_exception_contract(mode):
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            dedent(
                r"""
                import importlib
                import inspect
                import pickle
                import sys
                from http import HTTPStatus

                import pytest

                mode = sys.argv[1]
                if mode != "airflow":
                    from riir_airflow import _bootstrap

                    _bootstrap.activate()

                from airflow import DeprecatedImportWarning, exceptions as core
                from airflow import configuration
                from airflow.models import DagRun
                from airflow.sdk import exceptions as sdk
                from airflow.utils.state import DagRunState
                from airflow.utils.types import DagRunType

                assert importlib.import_module("airflow.exceptions") is core
                assert issubclass(core.AirflowConfigException, Exception)
                if mode == "riir":
                    assert core.AirflowConfigException is configuration.AirflowConfigException
                for name in (
                    "AirflowException", "AirflowNotFoundException", "AirflowOptionalProviderFeatureException",
                    "AirflowRescheduleException", "AirflowTimetableInvalid", "NodeNotFound",
                    "ParamValidationError", "TaskNotFound",
                ):
                    assert getattr(core, name) is getattr(sdk, name)

                with pytest.warns(DeprecatedImportWarning, match=r"Use airflow.sdk.exceptions.TaskDeferred") as caught:
                    from airflow.exceptions import TaskDeferred
                assert caught[0].filename == "<string>"
                assert TaskDeferred is sdk.TaskDeferred
                with pytest.raises(AttributeError):
                    core.InvalidName
                with pytest.raises(sdk.AirflowNotFoundException):
                    raise core.DagRunNotFound("missing")
                assert issubclass(core.InvalidPartitionKeyError, ValueError)
                assert core.AirflowBadRequest.status_code is HTTPStatus.BAD_REQUEST
                assert not issubclass(core.AirflowInternalRuntimeError, Exception)
                assert core.RemovedInAirflow4Warning.deprecated_since is None
                assert core.AirflowProviderDeprecationWarning.deprecated_provider_since is None

                try:
                    from airflow.providers.cncf.kubernetes.exceptions import (
                        PodMutationHookException, PodReconciliationError,
                    )
                except ImportError:
                    for cls in core.PodMutationHookException, core.PodReconciliationError:
                        with pytest.raises(sdk.AirflowException):
                            raise cls("pod error")
                else:
                    assert core.PodMutationHookException is PodMutationHookException
                    assert core.PodReconciliationError is PodReconciliationError

                duplicate = core.AirflowDagDuplicatedIdException("dag\udcff", "incoming.py", "existing.py")
                restored = pickle.loads(pickle.dumps(duplicate))
                assert type(restored) is type(duplicate)
                assert restored.args == ("dag\udcff", "incoming.py", "existing.py")
                assert str(restored) == str(duplicate)
                keyword_duplicate = core.AirflowDagDuplicatedIdException(
                    existing="existing.py", incoming="incoming.py", dag_id="dag\udcff",
                )
                assert keyword_duplicate.args == duplicate.args
                assert core.AirflowDagDuplicatedIdException.__str__(keyword_duplicate) == str(duplicate)
                assert tuple(inspect.signature(core.AirflowDagDuplicatedIdException).parameters) == (
                    "dag_id", "incoming", "existing",
                )

                syntax = core.FileSyntaxError(3, "unexpected token")
                assert syntax.line_no == 3 and syntax.message == "unexpected token"
                assert pickle.loads(pickle.dumps(syntax)) == syntax
                parse_error = core.AirflowFileParseException(
                    "Invalid file", "vars.json", [syntax, core.FileSyntaxError(None, "missing value")],
                )
                assert parse_error.msg == "Invalid file" and parse_error.file_path == "vars.json"
                assert parse_error.parse_errors == [syntax, core.FileSyntaxError(None, "missing value")]
                assert all(detail in str(parse_error) for detail in ("Invalid file", "unexpected token", "missing value"))
                assert core.DeserializationError().dag_id is None
                assert core.DeserializationError("demo").dag_id == "demo"
                assert str(core.DeserializationError("demo", "custom")) == "custom"
                assert str(core.DeserializationError(message="custom")) == "custom"
                assert core.DeserializationError(dag_id="demo", message=None).dag_id == "demo"
                try:
                    raise core.DeserializingResultError() from ValueError("broken")
                except ValueError as exc:
                    assert isinstance(exc.__cause__, ValueError) and "broken" in str(exc)

                run = DagRun(dag_id="demo", run_id="manual__one", state=DagRunState.QUEUED, run_type=DagRunType.MANUAL)
                run.id = 42
                error = core.DagRunAlreadyExists(run)
                assert isinstance(error, core.AirflowBadRequest)
                assert error.dag_run is run
                path, args, kwargs = error.serialize()
                assert path == "airflow.exceptions.DagRunAlreadyExists"
                assert args == ()
                copy = kwargs["dag_run"]
                assert type(copy) is DagRun and copy is not run
                for field in ("id", "dag_id", "run_id", "state", "run_type"):
                    assert getattr(copy, field) == getattr(run, field)
                assert str(core.DagRunAlreadyExists(**kwargs)) == str(error)
                """
            ),
            mode,
        ],
        capture_output=True,
        text=True,
        timeout=60,
    )
    assert result.returncode == 0, result.stdout + result.stderr
