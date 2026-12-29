"""Airflow object boundaries for the file-backed SQLite DAG.test executor loop."""

import json
import os
import re
import sys
import warnings
from contextlib import ExitStack
from datetime import datetime
from datetime import timezone as dt_timezone
from multiprocessing.connection import wait
from pathlib import Path
from unittest.mock import patch

from airflow.configuration import conf
from airflow.sdk.exceptions import TaskGroupCycleDeprecationWarning
from airflow.sdk.types import NOTSET

from riir_airflow import _lowlevel


def _datetime(value: str | None):
    if not value:
        return None
    parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
    return parsed if parsed.tzinfo else parsed.replace(tzinfo=dt_timezone.utc)


def _database_path() -> Path:
    return _lowlevel._sqlite_path(conf.get("database", "sql_alchemy_conn"), "DAG.test")


def _check_bundle_dag(dag, team):
    if team:
        from airflow.models.pool import Pool

        for task in dag.tasks:
            if task.pool == Pool.DEFAULT_POOL_NAME:
                task.pool = Pool.get_default_team_pool_name(team)

    with warnings.catch_warnings(record=True) as captured:
        warnings.simplefilter("always", TaskGroupCycleDeprecationWarning)
        dag.check_cycle()
    cycle = None
    for warning in captured:
        if issubclass(warning.category, TaskGroupCycleDeprecationWarning):
            cycle = str(warning.message)
        warnings.warn_explicit(
            warning.message,
            warning.category,
            warning.filename,
            warning.lineno,
            source=warning.source,
        )
    return cycle


def _sync_bundle(name, version, scan):
    from airflow.dag_processing.collection import update_dag_parsing_results_in_db
    from airflow.models.dagwarning import DagWarning, DagWarningType
    from airflow.serialization.serialized_objects import LazyDeserializedDAG
    from airflow.utils.session import create_session

    notices = set()
    for dag_id, dag in scan["dags"].items():
        if (cycle := scan["cycles"][dag_id]) is not None:
            notices.add(DagWarning(dag_id, DagWarningType.TASK_GROUP_CYCLE, cycle))
        for warning in scan["warnings"].get(dag.fileloc, ()):
            try:
                notices.add(DagWarning(dag_id, warning.warning_type, warning.message))
            except ValueError:
                # Python warning categories are not persisted as importer warnings.
                continue

    with create_session() as session:
        update_dag_parsing_results_in_db(
            name,
            version,
            [LazyDeserializedDAG.from_dag(dag) for dag in scan["dags"].values()],
            scan["errors"],
            None,
            notices,
            session=session,
            files_parsed=scan["parsed"],
            dag_source_codes=scan["sources"],
        )


def _sync_configured_bundle(dag, session):
    from airflow.dag_processing.bundles.manager import DagBundlesManager

    manager = DagBundlesManager()
    manager.sync_bundles_to_db(session=session)
    session.commit()
    for bundle in manager.get_all_dag_bundles():
        if not bundle.is_initialized:
            bundle.initialize()
        if str(bundle.path) not in sys.path:
            sys.path.append(str(bundle.path))
        team = (
            manager._bundle_config[bundle.name].team_name
            if conf.getboolean("core", "multi_team")
            else None
        )
        scan = _lowlevel._collect_bundle(
            bundle.name, bundle.path, _check_bundle_dag, team, dag.dag_id
        )
        if dag.dag_id in scan["dags"]:
            _sync_bundle(bundle.name, bundle.version, scan)
            break
    else:
        raise ValueError(f"No configured bundle contains {dag.dag_id}")


def _create_run(dag, session, run_after, logical_date, run_conf, local_scan):
    from airflow.models.dagrun import DagRun, get_or_create_dagrun
    from airflow.sdk import timezone
    from airflow.serialization.encoders import coerce_to_core_timetable
    from airflow.serialization.serialized_objects import DagSerialization
    from airflow.utils.types import DagRunTriggeredByType, DagRunType

    serialized = DagSerialization.deserialize_dag(DagSerialization.serialize_dag(dag))
    if local_scan is None:
        _sync_configured_bundle(dag, session)
    else:
        _sync_bundle("dags-folder", None, local_scan)

    now = timezone.utcnow()
    logical_date = (
        now if logical_date is NOTSET else timezone.coerce_datetime(logical_date)
    )
    run_after = timezone.coerce_datetime(run_after) or now
    interval = None
    if logical_date is not None:
        timetable = coerce_to_core_timetable(dag.timetable)
        interval = timetable.infer_manual_data_interval(run_after=logical_date)
    return get_or_create_dagrun(
        dag=serialized,
        start_date=now,
        logical_date=logical_date,
        data_interval=interval,
        run_after=run_after,
        run_id=DagRun.generate_run_id(
            run_type=DagRunType.MANUAL, logical_date=logical_date, run_after=run_after
        ),
        session=session,
        conf=run_conf,
        triggered_by=DagRunTriggeredByType.TEST,
        triggering_user_name="dag_test",
    )


def _queue(executor, payload, path, bundle):
    from airflow.executors.workloads import BundleInfo, ExecuteTask, TaskInstanceDTO

    ti = TaskInstanceDTO.model_validate_json(payload)
    workload = ExecuteTask(
        ti=ti,
        token=ExecuteTask.generate_token(str(ti.id), executor.jwt_generator),
        dag_rel_path=Path(path),
        bundle_info=BundleInfo(name=bundle),
        log_path=None,
    )
    executor.queue_workload(workload, session=None)


def _wait_for_worker(executor):
    # LocalExecutor reports both task dispatch and completion on its result pipe.
    wait(
        [
            executor.result_queue._reader,
            *(p.sentinel for p in executor.workers.values()),
        ]
    )


def _run_task(*, ti, task, run_triggerer=False):
    from airflow.executors.workloads import TaskInstanceDTO
    from airflow.sdk.api.datamodels._generated import TaskInstance
    from airflow.sdk.execution_time.comms import DeferTask
    from airflow.sdk.execution_time.supervisor import (
        InProcessTestSupervisor,
        run_task_in_process,
    )
    from airflow.sdk.serde import deserialize, serialize

    runtime = TaskInstance(
        id=ti.id,
        task_id=ti.task_id,
        dag_id=ti.dag_id,
        run_id=ti.run_id,
        try_number=ti.try_number,
        map_index=ti.region_index if task.get_needs_expansion() else -1,
        region_id=ti.region_id,
        region_index=ti.region_index,
        dag_version_id=ti.dag_version_id,
    )
    database = str(_database_path())
    if not isinstance(ti, TaskInstanceDTO):
        _lowlevel._queue_inline_task(database, runtime.id.hex)
    while True:
        result = run_task_in_process(ti=runtime, task=task)
        msg = result.msg
        if not run_triggerer or not isinstance(msg, DeferTask):
            if not isinstance(ti, TaskInstanceDTO):
                ti.state = result.state
            return result
        trigger = _lowlevel._trigger_class(msg)(**deserialize(msg.trigger_kwargs))
        event = InProcessTestSupervisor.run_trigger_in_process(
            trigger=trigger, ti=runtime
        )
        kwargs = deserialize(msg.next_kwargs) if msg.next_kwargs else {}
        if event:
            kwargs["event"] = event.payload
        _lowlevel._queue_inline_task(
            database, runtime.id.hex, msg.next_method, json.dumps(serialize(kwargs))
        )


def _run_test(
    dag,
    run_after=None,
    logical_date=NOTSET,
    run_conf=None,
    conn_file_path=None,
    variable_file_path=None,
    use_executor=False,
    mark_success_pattern=None,
):
    database = _database_path()
    executor = None
    pattern = (
        re.compile(mark_success_pattern) if mark_success_pattern is not None else None
    )

    def dispatch(executor, payload, path, bundle):
        if executor is not None:
            return _queue(executor, payload, path, bundle)
        from airflow.executors.workloads import TaskInstanceDTO

        ti = TaskInstanceDTO.model_validate_json(payload)
        return _run_task(ti=ti, task=dag.get_task(ti.task_id), run_triggerer=True)

    with ExitStack() as stack:
        files = {}
        if conn_file_path:
            files["connections_file_path"] = str(conn_file_path)
        if variable_file_path:
            files["variables_file_path"] = str(variable_file_path)
        if files:
            stack.enter_context(
                patch.dict(
                    os.environ,
                    {
                        "AIRFLOW__SECRETS__BACKEND": "airflow.secrets.local_filesystem.LocalFilesystemBackend",
                        "AIRFLOW__SECRETS__BACKEND_KWARGS": json.dumps(files),
                    },
                )
            )
        dag.validate()
        local_scan = _lowlevel._prepare_local_bundle(
            str(database), _check_bundle_dag, dag.dag_id
        )
        separate = bool(
            use_executor
            and "airflow.settings" not in sys.modules
            and local_scan
            and local_scan.get("stored")
            and conf.get("core", "executor") == "LocalExecutor"
        )
        if use_executor and not separate:
            from airflow.executors.base_executor import ExecutorLoader
            from airflow.executors.local_executor import LocalExecutor

            executor = ExecutorLoader.get_default_executor()
            if executor is not None and not isinstance(executor, LocalExecutor):
                raise NotImplementedError("DAG test execution requires LocalExecutor")
        if local_scan and local_scan.get("stored"):
            identity = _lowlevel._create_manual_run(
                str(database),
                dag,
                local_scan["stored"],
                run_after,
                logical_date,
                json.dumps(run_conf or {}, allow_nan=False),
            )
            run = None
        else:
            from airflow.utils.session import create_session

            session = stack.enter_context(create_session(scoped=False))
            run = _create_run(
                dag, session, run_after, logical_date, run_conf, local_scan
            )
            identity = run.id
            session.commit()
        if executor is not None:
            executor.start()
            stack.callback(executor.end)
        native = run is None and executor is None
        result = _lowlevel._run_test_tasks(
            str(database),
            identity,
            dag,
            executor,
            None if native else dispatch,
            _wait_for_worker,
            pattern,
            separate,
        )
        if native:
            return result
        if run is None:
            from airflow.models.dagrun import DagRun
            from airflow.utils.session import create_session

            with create_session(scoped=False) as session:
                return session.get(DagRun, identity)
        session.refresh(run)
        success = run.state == "success"
        callbacks = dag.on_success_callback if success else dag.on_failure_callback
        if callbacks:
            run.execute_dag_callbacks(
                dag,
                success=success,
                reason="success" if success else "task_failure",
                session=session,
            )
        return run
