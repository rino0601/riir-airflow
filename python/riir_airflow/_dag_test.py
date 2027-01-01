"""Airflow object boundaries for the file-backed SQLite DAG.test executor loop."""

import json
import os
import re
import sys
from contextlib import ExitStack
from multiprocessing.connection import wait
from pathlib import Path
from unittest.mock import patch

from airflow.configuration import conf
from airflow.sdk.definitions.param import NOTSET

from riir_airflow import _lowlevel


def _database_path() -> Path:
    return _lowlevel._sqlite_path(conf.get("database", "sql_alchemy_conn"), "DAG.test")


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
        stored = _lowlevel._prepare_local_bundle(str(database), dag.dag_id)
        separate = bool(
            use_executor
            and "airflow.settings" not in sys.modules
            and conf.get("core", "executor") == "LocalExecutor"
        )
        if use_executor and not separate:
            from airflow.executors.base_executor import ExecutorLoader
            from airflow.executors.local_executor import LocalExecutor

            executor = ExecutorLoader.get_default_executor()
            if executor is not None and not isinstance(executor, LocalExecutor):
                raise NotImplementedError("DAG test execution requires LocalExecutor")
        identity = _lowlevel._create_manual_run(
            str(database),
            dag,
            stored,
            run_after,
            logical_date,
            json.dumps(run_conf or {}, allow_nan=False),
        )
        if executor is not None:
            executor.start()
            stack.callback(executor.end)
        # Installed asset operators and execution hooks use the SDK supervisor.
        supervised = "airflow.settings" in sys.modules and any(
            task.inlets
            or task.outlets
            or getattr(task, "execution_timeout", None)
            or getattr(task, "_pre_execute_hook", None)
            for task in dag.tasks
        )
        native = executor is None
        result = _lowlevel._run_test_tasks(
            str(database),
            identity,
            dag,
            executor,
            None if native and not supervised else dispatch,
            _wait_for_worker,
            pattern,
            separate,
        )
        if native:
            return result
        from airflow.models.dagrun import DagRun
        from airflow.utils.session import create_session

        with create_session(scoped=False) as session:
            return session.get(DagRun, identity)
