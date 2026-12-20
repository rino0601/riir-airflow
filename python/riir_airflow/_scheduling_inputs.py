"""Airflow object conversions for the native scheduler."""

import json
import sys
from datetime import timezone as dt_timezone
from functools import cached_property
from pathlib import Path
from uuid import UUID

from airflow.configuration import conf
from airflow.executors.base_executor import get_execution_api_server_url
from airflow.executors.workloads import BundleInfo, ExecuteTask, TaskInstanceDTO
from airflow.listeners.listener import get_listener_manager
from airflow.models.dag import DagModel
from airflow.models.dag_version import DagVersion
from airflow.models.dagbag import CachedDBDagBag
from airflow.models.dagrun import DagRun
from airflow.models.taskinstance import SENTINEL_REGION_ID
from airflow.models.taskinstance import TaskInstance as TI
from airflow.sdk import timezone
from airflow.sdk.execution_time.coordinator import get_coordinator_manager
from airflow.serialization.definitions.baseoperator import DEFAULT_OPERATOR_DEPS
from airflow.settings import task_instance_mutation_hook
from airflow.utils.log.task_log_address import TaskLogContext, render_task_log_filename
from airflow.utils.session import create_session
from airflow.utils.state import DagRunState
from airflow.utils.types import DagRunTriggeredByType, DagRunType
from sqlalchemy.dialects.sqlite import dialect
from sqlalchemy.engine import make_url

from riir_airflow import _lowlevel
from riir_airflow._dag_test import _datetime
from riir_airflow.executors.asgi_executor import AsgiExecutor


def _json(value: str | None):
    return json.loads(value) if value else None


def _uuid(value: str | None) -> UUID | None:
    return UUID(hex=value) if value else None


def _sql_datetime(value) -> str | None:
    if value is None:
        return None
    parsed = _datetime(value) if isinstance(value, str) else value
    return parsed.astimezone(dt_timezone.utc).strftime("%Y-%m-%d %H:%M:%S.%f")


_SCHEDULE_TYPES = frozenset(
    {
        "CronDataIntervalTimetable",
        "CronTriggerTimetable",
        "DeltaDataIntervalTimetable",
        "DeltaTriggerTimetable",
    }
)
_TIMETABLE_MODULES = frozenset(
    {"airflow.timetables.interval", "airflow.timetables.trigger"}
)
_RUN_CONFIG = TI.__table__.c.executor_config.type.bind_processor(dialect())
_RUN_CARRIER = DagRun.__table__.c.context_carrier.type.bind_processor(dialect())
_TI_CARRIER = TI.__table__.c.context_carrier.type.bind_processor(dialect())


def _database_path() -> Path:
    url = make_url(conf.get("database", "sql_alchemy_conn"))
    if (
        url.get_backend_name() != "sqlite"
        or not url.database
        or url.database == ":memory:"
        or str(url.query.get("uri", "")).lower() in {"true", "yes", "on", "1"}
    ):
        raise ValueError("native scheduler requires a file-backed SQLite database")
    return Path(url.database)


class SchedulingInputs:
    def __init__(self):
        self.database = _database_path()
        if conf.getboolean("core", "multi_team", fallback=False) or conf.getboolean(
            "state_store", "clear_on_success"
        ):
            raise ValueError(
                "native scheduling does not support multi-team or state store cleanup"
            )
        if (
            get_listener_manager().has_listeners
            or get_coordinator_manager().has_coordinators()
            or not getattr(task_instance_mutation_hook, "is_noop", False)
        ):
            raise ValueError("native scheduling requires standard task and run hooks")

        self.run_limit = DagRun.DEFAULT_DAGRUNS_TO_EXAMINE
        self.create_limit = DagModel.NUM_DAGS_PER_DAGRUN_QUERY
        self.create_runs = conf.getboolean(
            "scheduler", "use_job_schedule", fallback=True
        )
        self.health_threshold = conf.getint(
            "scheduler", "scheduler_health_check_threshold"
        )
        self.dag_bag = CachedDBDagBag(
            load_op_links=False,
            cache_size=conf.getint("scheduler", "dag_cache_size"),
            cache_ttl=conf.getint("scheduler", "dag_cache_ttl"),
            stats_prefix="scheduler",
        )

    @cached_property
    def jwt_generator(self):
        return AsgiExecutor().jwt_generator

    def prepare_scheduled_runs(self, dtos: list[dict]) -> list[dict] | None:
        prepared: list[dict] = []
        for candidate in dtos:
            allowed = _json(candidate["allowed_run_types"])
            if (
                candidate["timetable_type"] not in _SCHEDULE_TYPES
                or candidate["timetable_partitioned"]
                or candidate["timetable_asset_gated"]
                or candidate["asset_expression"] is not None
                or candidate["deadline"] is not None
                or candidate["has_task_concurrency_limits"]
                or (allowed is not None and "scheduled" not in allowed)
            ):
                return None
            version = _uuid(candidate["dag_version_id"])
            dag = self._load_dag(candidate["dag_id"], version)
            if dag is None or version is None:
                return None
            bundle_version = (
                None
                if getattr(dag, "disable_bundle_versioning", False)
                else candidate["bundle_version"]
            )
            timetable = dag.timetable
            if (
                not timetable.periodic
                or timetable.partitioned
                or timetable.asset_gated
                or timetable.asset_triggered
                or type(timetable).__module__ not in _TIMETABLE_MODULES
                or dag.has_dynamic_nodes
                or dag.deadline
            ):
                return None
            model = DagModel(
                dag_id=candidate["dag_id"],
                next_dagrun=_datetime(candidate["next_dagrun"]),
                next_dagrun_data_interval_start=_datetime(
                    candidate["next_dagrun_data_interval_start"]
                ),
                next_dagrun_data_interval_end=_datetime(
                    candidate["next_dagrun_data_interval_end"]
                ),
                next_dagrun_create_after=_datetime(
                    candidate["next_dagrun_create_after"]
                ),
            )
            next_info = timetable.next_run_info_from_dag_model(dag_model=model)
            if (
                next_info is None
                or next_info.partition_key is not None
                or next_info.partition_date is not None
            ):
                return None
            existing = candidate.get("existing_run")
            if existing is not None:
                reference = DagRun(
                    dag_id=existing["dag_id"],
                    run_id=existing["run_id"],
                    logical_date=_datetime(existing["logical_date"]),
                    data_interval=(
                        (
                            _datetime(existing["data_interval_start"]),
                            _datetime(existing["data_interval_end"]),
                        )
                        if existing["data_interval_start"]
                        and existing["data_interval_end"]
                        else None
                    ),
                    run_after=_datetime(existing["run_after"]),
                    run_type=existing["run_type"],
                )
            else:
                run_id = timetable.generate_run_id(
                    run_type=DagRunType.SCHEDULED,
                    run_after=next_info.run_after,
                    data_interval=next_info.data_interval,
                    partition_key=None,
                )
                reference = DagRun(
                    dag_id=candidate["dag_id"],
                    run_id=run_id,
                    logical_date=next_info.logical_date,
                    data_interval=next_info.data_interval,
                    run_after=next_info.run_after,
                    conf={},
                    run_type=DagRunType.SCHEDULED,
                    triggered_by=DagRunTriggeredByType.TIMETABLE,
                    state=DagRunState.QUEUED,
                    creating_job_id=candidate["job_id"],
                    bundle_version=bundle_version,
                )
                reference.created_dag_version_id = version
                reference.log_template_id = candidate["log_template_id"]
            model.calculate_dagrun_date_fields(dag=dag, reference_run=reference)
            tasks: list[dict] = []
            if existing is None:
                for task in dag.task_dict.values():
                    if task.get_needs_expansion():
                        return None
                    if (
                        task.start_date is not None
                        and reference.logical_date is not None
                        and task.start_date > reference.logical_date
                    ):
                        continue
                    if (
                        task.end_date is not None
                        and reference.logical_date is not None
                        and reference.logical_date > task.end_date
                    ):
                        continue
                    mapping = TI.insert_mapping(
                        reference.run_id,
                        task,
                        region_index=-1,
                        region_id=SENTINEL_REGION_ID,
                        dag_version_id=version,
                        dag_run=reference,
                    )
                    if mapping["executor_config"] or mapping["executor"]:
                        return None
                    mapping.update(
                        id=_lowlevel.uuid7_hex(),
                        region_id=mapping["region_id"].hex,
                        dag_version_id=version.hex,
                        is_stub=bool(mapping["is_stub"]),
                        executor_config=_RUN_CONFIG(mapping["executor_config"]),
                        task_display_name=mapping["_task_display_property_value"],
                        context_carrier=json.dumps(
                            _TI_CARRIER(mapping["context_carrier"])
                        ),
                    )
                    tasks.append(mapping)
            run_dto = None
            if existing is None:
                run_dto = {
                    "dag_id": reference.dag_id,
                    "run_id": reference.run_id,
                    "logical_date": _sql_datetime(reference.logical_date),
                    "data_interval_start": _sql_datetime(reference.data_interval_start),
                    "data_interval_end": _sql_datetime(reference.data_interval_end),
                    "run_after": _sql_datetime(reference.run_after),
                    "queued_at": _sql_datetime(reference.queued_at),
                    "state": DagRunState.QUEUED.value,
                    "run_type": DagRunType.SCHEDULED.value,
                    "triggered_by": DagRunTriggeredByType.TIMETABLE.name,
                    "bundle_version": bundle_version,
                    "conf": json.dumps(reference.conf or {}),
                    "creating_job_id": candidate["job_id"],
                    "log_template_id": reference.log_template_id,
                    "created_at": _sql_datetime(reference.queued_at),
                    "updated_at": _sql_datetime(reference.queued_at),
                    "context_carrier": json.dumps(
                        _RUN_CARRIER(reference.context_carrier)
                    ),
                    "created_dag_version_id": version.hex,
                }
            prepared.append(
                {
                    "dag_id": candidate["dag_id"],
                    "run": run_dto,
                    "tasks": tasks,
                    "next": {
                        "next_dagrun": _sql_datetime(model.next_dagrun),
                        "next_dagrun_data_interval_start": _sql_datetime(
                            model.next_dagrun_data_interval_start
                        ),
                        "next_dagrun_data_interval_end": _sql_datetime(
                            model.next_dagrun_data_interval_end
                        ),
                        "next_dagrun_create_after": _sql_datetime(
                            model.next_dagrun_create_after
                        ),
                    },
                }
            )
        return prepared

    def prepare_dependency_graphs(self, dtos: list[dict]) -> list[dict | None]:
        graphs: list[dict | None] = []
        for dto in dtos:
            version = _uuid(dto["created_dag_version_id"])
            if not dto["bundle_version"]:
                with create_session() as session:
                    latest = DagVersion.get_latest_version(
                        dto["dag_id"], session=session
                    )
                if latest is None or latest.id != version:
                    graphs.append(None)
                    continue
            logical_date = (
                _datetime(dto["logical_date"]) if dto["logical_date"] else None
            )
            if logical_date is not None and logical_date > timezone.utcnow():
                graphs.append(None)
                continue
            dag = self._load_dag(dto["dag_id"], version)
            if (
                dag is None
                or dag.partial
                or dag.has_dynamic_nodes
                or dag.deadline
                or dag.dagrun_timeout is not None
                or getattr(dag, "has_task_concurrency_limits", False)
                or dag.has_on_failure_callback
                or dag.has_on_success_callback
                or dag.max_consecutive_failed_dag_runs > 0
            ):
                graphs.append(None)
                continue
            upstreams: dict[str, list[str]] = {}
            for task in dag.task_dict.values():
                if (
                    task.deps != DEFAULT_OPERATOR_DEPS
                    or getattr(task.trigger_rule, "value", task.trigger_rule)
                    != "all_success"
                    or task.depends_on_past
                    or task.wait_for_downstream
                    or task.wait_for_past_depends_before_skipping
                    or task.max_active_tis_per_dag is not None
                    or task.max_active_tis_per_dagrun is not None
                    or task.get_needs_expansion()
                    or task.inherits_from_skipmixin
                    or task._can_skip_downstream
                    or task._is_empty
                    or task.is_setup
                    or task.is_teardown
                    or (
                        logical_date
                        and task.start_date
                        and logical_date < task.start_date
                    )
                    or (logical_date and task.end_date and logical_date > task.end_date)
                    or task.inlets
                    or task.outlets
                    or task.executor is not None
                    or task.start_from_trigger
                    or task.start_trigger_args is not None
                    or task.on_failure_fail_dagrun
                    or any(
                        getattr(task, f"has_on_{event}_callback")
                        for event in (
                            "execute",
                            "failure",
                            "retry",
                            "skipped",
                            "success",
                        )
                    )
                ):
                    upstreams = {}
                    break
                upstreams[task.task_id] = sorted(task.upstream_task_ids)
            graphs.append(
                {
                    "upstreams": upstreams,
                    "leaves": [
                        task.task_id
                        for task in dag.tasks
                        if not task.downstream_task_ids
                    ],
                }
                if upstreams
                else None
            )
        return graphs

    def prepare_workload(self, dto: dict) -> tuple[str, str, str] | None:
        version = _uuid(dto["dag_version_id"])
        dag = self._load_dag(dto["dag_id"], version)
        if (
            dag is None
            or dto["task_id"] not in dag.task_dict
            or not dto["relative_fileloc"]
        ):
            return None
        task = dag.get_task(dto["task_id"])
        if task.outlets:
            return None
        ti = TaskInstanceDTO(
            id=dto["id"],
            task_id=dto["task_id"],
            dag_id=dto["dag_id"],
            run_id=dto["run_id"],
            dag_version_id=version,
            try_number=dto["try_number"],
            pool_slots=dto["pool_slots"],
            priority_weight=dto["priority_weight"] or 0,
            context_carrier=_json(dto["context_carrier"]),
            queue=dto["queue"],
        )
        bundle_version = dto["bundle_version"]
        bundle = BundleInfo(
            name=dto["bundle_name"],
            version=bundle_version,
            version_data=(
                _json(dto["version_data"])
                if bundle_version and bundle_version == dto["version_bundle_version"]
                else None
            ),
        )
        context = TaskLogContext(
            filename_template=conf.get("logging", "log_filename_template"),
            logical_date=_datetime(dto["logical_date"] or dto["run_after"]).isoformat(),
            data_interval_start=(
                _datetime(dto["data_interval_start"]).isoformat()
                if dto["data_interval_start"]
                else ""
            ),
            data_interval_end=(
                _datetime(dto["data_interval_end"]).isoformat()
                if dto["data_interval_end"]
                else ""
            ),
        )
        server = get_execution_api_server_url(conf)
        workload = ExecuteTask(
            ti=ti,
            dag_rel_path=Path(dto["relative_fileloc"]),
            token=ExecuteTask.generate_token(str(ti.id), self.jwt_generator),
            log_path=render_task_log_filename(ti, ti.try_number, context=context),
            bundle_info=bundle,
        )
        return (
            _lowlevel.uuid7_hex(),
            sys.executable,
            json.dumps(
                {"workload": workload.model_dump(mode="json"), "server": server}
            ),
        )

    def _load_dag(self, dag_id: str, version: UUID | None):
        with create_session(scoped=False) as session:
            if version is None:
                latest = DagVersion.get_latest_version(dag_id, session=session)
                if latest is None:
                    return None
                version = latest.id
            return self.dag_bag.get_dag(version, session=session)
