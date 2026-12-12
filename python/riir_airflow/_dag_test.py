"""Airflow object boundaries for the file-backed SQLite DAG.test executor loop."""

from multiprocessing.connection import wait
from pathlib import Path

from airflow.dag_processing.bundles.manager import DagBundlesManager
from airflow.dag_processing.dagbag import BundleDagBag, sync_bag_to_db
from airflow.executors.base_executor import ExecutorLoader
from airflow.executors.local_executor import LocalExecutor
from airflow.executors.workloads import BundleInfo, ExecuteTask, TaskInstanceDTO
from airflow.models.dagrun import DagRun, get_or_create_dagrun
from airflow.sdk import timezone
from airflow.serialization.encoders import coerce_to_core_timetable
from airflow.serialization.serialized_objects import DagSerialization
from airflow.utils.session import create_session
from airflow.utils.types import DagRunTriggeredByType, DagRunType

from riir_airflow import _lowlevel
from riir_airflow.scheduler import _database_path


def _create_run(dag, session):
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
    timetable = coerce_to_core_timetable(dag.timetable)
    return get_or_create_dagrun(
        dag=serialized,
        start_date=now,
        logical_date=now,
        data_interval=timetable.infer_manual_data_interval(run_after=now),
        run_after=now,
        run_id=DagRun.generate_run_id(
            run_type=DagRunType.MANUAL, logical_date=now, run_after=now
        ),
        session=session,
        conf=None,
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


def _run_executor_test(dag):
    database = _database_path()
    executor = ExecutorLoader.get_default_executor()
    if type(executor) is not LocalExecutor:
        raise NotImplementedError("DAG test execution requires LocalExecutor")
    with create_session(scoped=False) as session:
        run = _create_run(dag, session)
        identity = run.id
        session.commit()
        executor.start()
        try:
            _lowlevel._run_test_tasks(
                str(database), identity, dag, executor, _queue, _wait_for_worker
            )
        finally:
            executor.end()
        session.refresh(run)
        return run
