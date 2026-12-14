"""Airflow object boundaries for the file-backed SQLite DAG.test executor loop."""

import json
import os
import re
from contextlib import ExitStack
from datetime import datetime
from datetime import timezone as dt_timezone
from multiprocessing.connection import wait
from pathlib import Path
from unittest.mock import patch

from airflow.configuration import conf
from airflow.dag_processing.bundles.manager import DagBundlesManager
from airflow.dag_processing.dagbag import BundleDagBag, sync_bag_to_db
from airflow.executors.base_executor import ExecutorLoader
from airflow.executors.local_executor import LocalExecutor
from airflow.executors.workloads import BundleInfo, ExecuteTask, TaskInstanceDTO
from airflow.models.dagrun import DagRun, get_or_create_dagrun
from airflow.sdk import timezone
from airflow.sdk.definitions._internal.types import NOTSET
from airflow.serialization.encoders import coerce_to_core_timetable
from airflow.serialization.serialized_objects import DagSerialization
from airflow.utils.session import create_session
from airflow.utils.types import DagRunTriggeredByType, DagRunType
from sqlalchemy.engine import make_url

from riir_airflow import _lowlevel


def _datetime(value: str | None):
    if not value:
        return None
    parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
    return parsed if parsed.tzinfo else parsed.replace(tzinfo=dt_timezone.utc)


def _database_path() -> Path:
    url = make_url(conf.get("database", "sql_alchemy_conn"))
    if (
        url.get_backend_name() != "sqlite"
        or not url.database
        or url.database == ":memory:"
        or str(url.query.get("uri", "")).lower() in {"true", "yes", "on", "1"}
    ):
        raise ValueError("native DAG.test requires a file-backed SQLite database")
    return Path(url.database)


def _create_run(dag, session, run_after, logical_date, run_conf):
    dag.validate()
    serialized = DagSerialization.deserialize_dag(DagSerialization.serialize_dag(dag))
    manager = DagBundlesManager()
    manager.sync_bundles_to_db(session=session)
    session.commit()
    for bundle in manager.get_all_dag_bundles():
        if not bundle.is_initialized:
            bundle.initialize()
        bag = BundleDagBag(
            dag_folder=bundle.path, bundle_path=bundle.path, bundle_name=bundle.name
        )
        if dag.dag_id in bag.dag_ids:
            sync_bag_to_db(bag, bundle.name, bundle.version)
            break
    else:
        raise ValueError(f"No configured bundle contains {dag.dag_id}")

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
    from airflow.sdk._shared.module_loading import import_string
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
        trigger = import_string(msg.classpath)(**deserialize(msg.trigger_kwargs))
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
    executor = ExecutorLoader.get_default_executor() if use_executor else None
    if executor is not None and not isinstance(executor, LocalExecutor):
        raise NotImplementedError("DAG test execution requires LocalExecutor")
    pattern = (
        re.compile(mark_success_pattern) if mark_success_pattern is not None else None
    )

    def dispatch(executor, payload, path, bundle):
        if executor is not None:
            return _queue(executor, payload, path, bundle)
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
        session = stack.enter_context(create_session(scoped=False))
        run = _create_run(dag, session, run_after, logical_date, run_conf)
        identity = run.id
        session.commit()
        if executor is not None:
            executor.start()
            stack.callback(executor.end)
        _lowlevel._run_test_tasks(
            str(database), identity, dag, executor, dispatch, _wait_for_worker, pattern
        )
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
