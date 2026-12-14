import subprocess
import sys
from textwrap import dedent

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir", "core-first"])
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
                if mode == "core-first":
                    from airflow import exceptions as preloaded
                    from airflow.exceptions import AirflowBadRequest as PreloadedBadRequest
                if mode != "airflow":
                    from riir_airflow import _bootstrap

                    _bootstrap.activate()

                from airflow import DeprecatedImportWarning, exceptions as core
                from airflow._shared.configuration.exceptions import AirflowConfigException
                from airflow.models import DagRun
                from airflow.sdk import exceptions as sdk
                from airflow.utils.state import DagRunState
                from airflow.utils.types import DagRunType

                assert importlib.import_module("airflow.exceptions") is core
                if mode == "core-first":
                    assert core is preloaded and core.AirflowBadRequest is PreloadedBadRequest
                assert core.AirflowConfigException is AirflowConfigException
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
                with pytest.raises(AttributeError, match="has no attribute 'InvalidName'"):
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
                assert str(restored) == "Ignoring DAG dag\udcff from incoming.py - also found in existing.py"
                keyword_duplicate = core.AirflowDagDuplicatedIdException(
                    existing="existing.py", incoming="incoming.py", dag_id="dag\udcff",
                )
                assert keyword_duplicate.args == duplicate.args
                assert core.AirflowDagDuplicatedIdException.__str__(keyword_duplicate) == str(duplicate)
                assert tuple(inspect.signature(core.AirflowDagDuplicatedIdException).parameters) == (
                    "dag_id", "incoming", "existing",
                )

                syntax = core.FileSyntaxError(3, "unexpected token")
                assert str(syntax) == "unexpected token. Line number: 3,"
                assert pickle.loads(pickle.dumps(syntax)) == syntax
                parse_error = core.AirflowFileParseException(
                    "Invalid file", "vars.json", [syntax, core.FileSyntaxError(None, "missing value")],
                )
                assert str(parse_error) == (
                    "Invalid file\nFilename: vars.json\n\n"
                    "==================== Parse error   1 ====================\nunexpected token\nLine number:  3\n"
                    "==================== Parse error   2 ====================\nmissing value\n"
                )
                assert str(core.DeserializationError()) == "Missing Dag ID in serialized Dag"
                assert str(core.DeserializationError("demo")) == (
                    "An unexpected error occurred while trying to deserialize Dag 'demo'"
                )
                assert str(core.DeserializationError("demo", "custom")) == "custom"
                assert str(core.DeserializationError(message="custom")) == "custom"
                assert core.DeserializationError(dag_id="demo", message=None).dag_id == "demo"
                try:
                    raise core.DeserializingResultError() from ValueError("broken")
                except ValueError as exc:
                    assert str(exc).endswith("Cause: broken")

                run = DagRun(dag_id="demo", run_id="manual__one", state=DagRunState.QUEUED, run_type=DagRunType.MANUAL)
                run.id = 42
                error = core.DagRunAlreadyExists(run)
                assert isinstance(error, core.AirflowBadRequest)
                assert str(error) == "A DAG Run already exists for DAG demo with run id manual__one"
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
