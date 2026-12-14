import subprocess
import sys
from textwrap import dedent

import pytest


@pytest.mark.parametrize("mode", ["airflow", "riir", "provider-first"])
def test_sdk_exception_contract(mode):
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            dedent(
                r"""
                import importlib
                import pickle
                import sys
                import warnings
                from datetime import timedelta
                from http import HTTPStatus

                import pendulum
                import pytest

                mode = sys.argv[1]
                if mode == "provider-first":
                    from airflow.exceptions import AirflowException as PreloadedError
                    from airflow.providers.standard.sensors.time_delta import TimeDeltaSensor
                    from airflow.sdk import exceptions as preloaded

                if mode != "airflow":
                    from riir_airflow import _bootstrap

                    _bootstrap.activate()
                from airflow import exceptions as core
                from airflow.providers.standard.operators.empty import EmptyOperator
                from airflow.providers.standard.operators.trigger_dagrun import TriggerDagRunOperator
                from airflow.providers.standard.sensors.time_delta import TimeDeltaSensor
                from airflow.sdk import Asset, DAG, TriggerRule, exceptions as sdk
                from airflow.sdk._shared.configuration.exceptions import AirflowConfigException
                from airflow.sdk.definitions.asset import AssetUniqueKey
                from airflow.sdk.execution_time.comms import ErrorResponse

                assert sys.modules["airflow.sdk.exceptions"] is sdk
                if mode == "provider-first":
                    assert preloaded is sdk and PreloadedError is sdk.AirflowException
                for name in (
                    "AirflowException", "AirflowNotFoundException",
                    "AirflowOptionalProviderFeatureException", "NodeNotFound", "TaskNotFound",
                    "TaskDeferred", "AirflowRescheduleException", "AirflowSkipException",
                ):
                    with warnings.catch_warnings():
                        warnings.simplefilter("ignore", DeprecationWarning)
                        assert getattr(core, name) is getattr(sdk, name), name
                assert sdk.AirflowConfigException is AirflowConfigException

                assert sdk.AirflowException.status_code is HTTPStatus.INTERNAL_SERVER_ERROR
                assert sdk.AirflowNotFoundException.status_code is HTTPStatus.NOT_FOUND

                for base in ValueError, sdk.AirflowException:
                    with pytest.raises(base):
                        raise sdk.ParamValidationError("invalid")
                with pytest.raises(KeyError, match="^missing$"):
                    raise sdk.NodeNotFound("missing")
                with pytest.raises(PermissionError):
                    raise sdk.AirflowSecretsBackendAccessDenied("denied")
                for signal in (sdk.AirflowTaskTimeout, sdk.AirflowTaskTerminated, sdk.TaskAwaitingInput):
                    assert issubclass(signal, BaseException) and not issubclass(signal, Exception)

                response = ErrorResponse(error="PERMISSION_DENIED", detail={"message": "denied"})
                assert response.error is sdk.ErrorType.PERMISSION_DENIED
                assert str(sdk.AirflowRuntimeError(response)) == "PERMISSION_DENIED: {'message': 'denied'}"
                assert str(sdk.AirflowRuntimeError(error=response)) == "PERMISSION_DENIED: {'message': 'denied'}"
                assert pickle.loads(pickle.dumps(response.error)) is sdk.ErrorType.PERMISSION_DENIED

                inactive = sdk.AirflowInactiveAssetInInletOrOutletException(
                    [AssetUniqueKey(name="my's", uri="file://x"),
                     Asset.ref(name="n"), Asset.ref(uri="file://y"), 42]
                )
                assert isinstance(inactive, sdk.AirflowFailException)
                assert inactive.inactive_assets_message == (
                    'Asset(name="my\'s", uri=\'file://x\'), Asset.ref(name=\'n\'), Asset.ref(uri=\'file://y\'), 42'
                )
                assert str(inactive).endswith(": " + inactive.inactive_assets_message)
                assert str(sdk.UnmappableXComTypePushed([], 1, "")) == "unmappable return type 'list[int][str]'"
                assert str(sdk.XComForMappingNotPushed()) == "did not push XCom for task mapping"
                assert str(sdk.TaskAlreadyInTaskGroup("t", None, "g")) == (
                    "cannot add 't' to 'g' (already in the DAG's root group)"
                )

                future = pendulum.datetime(9998, 1, 1)
                with DAG("exception_contract", fail_fast=True):
                    with pytest.raises(sdk.FailFastDagInvalidTriggerRule, match=r"TriggerRule\.ALL_SUCCESS"):
                        EmptyOperator(task_id="invalid", trigger_rule=TriggerRule.ALL_DONE)
                    sensor = TimeDeltaSensor(task_id="wait", delta=timedelta(seconds=1), deferrable=True)
                with pytest.raises(sdk.TaskDeferred) as caught:
                    try:
                        sensor.execute({"data_interval_end": future})
                    except Exception as exc:
                        raise AssertionError("ordinary handler intercepted provider deferral") from exc
                deferred = caught.value
                assert deferred.method_name == "execute_complete"
                assert deferred.trigger.moment == future.add(seconds=1)
                assert repr(deferred) == f"<TaskDeferred trigger={deferred.trigger} method=execute_complete>"

                trigger = TriggerDagRunOperator(
                    task_id="trigger", trigger_dag_id="target", trigger_run_id="run",
                    run_after=future, note="requested", openlineage_inject_parent_info=False,
                )
                with pytest.raises(sdk.DagRunTriggerException) as caught:
                    trigger.execute({})
                requested = caught.value
                assert (requested.trigger_dag_id, requested.dag_run_id) == ("target", "run")
                assert requested.run_after == future and requested.note == "requested"

                xcom = sdk.XComNotFound("dag", "task", "key")
                assert str(xcom) == 'XComArg result from task at dag with key="key" is not found!'
                assert str(sdk.XComNotFound("dag", "task", "\udcff")).endswith(
                    'key="\udcff" is not found!'
                )
                for error, fields in (
                    (sdk.AirflowException("message"), ()),
                    (sdk.AirflowRescheduleException(future), ("reschedule_date",)),
                    (xcom, ("dag_id", "task_id", "key")),
                    (deferred, ("trigger", "method_name", "kwargs", "timeout")),
                    (sdk.TaskAwaitingInput(method_name="resume", kwargs={"answer": 42}),
                     ("method_name", "kwargs", "timeout")),
                ):
                    path, args, kwargs = error.serialize()
                    module, _, name = path.rpartition(".")
                    assert module == "airflow.sdk.exceptions"
                    cls = getattr(importlib.import_module(module), name)
                    assert cls is type(error)
                    assert kwargs == {attr: getattr(error, attr) for attr in fields}
                    assert args == (() if fields else (str(error),))
                    assert cls(*args, **kwargs).serialize() == error.serialize()
                restored = pickle.loads(pickle.dumps(sdk.AirflowException("message")))
                assert type(restored) is sdk.AirflowException and restored.args == ("message",)
                """
            ),
            mode,
        ],
        capture_output=True,
        text=True,
        timeout=60,
    )
    assert result.returncode == 0, result.stdout + result.stderr
