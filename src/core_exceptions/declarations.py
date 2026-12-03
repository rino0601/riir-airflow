#
# Licensed to the Apache Software Foundation (ASF) under one
# or more contributor license agreements.  See the NOTICE file
# distributed with this work for additional information
# regarding copyright ownership.  The ASF licenses this file
# to you under the Apache License, Version 2.0 (the
# "License"); you may not use this file except in compliance
# with the License.  You may obtain a copy of the License at
#
#   http://www.apache.org/licenses/LICENSE-2.0
#
# Unless required by applicable law or agreed to in writing,
# software distributed under the License is distributed on an
# "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY
# KIND, either express or implied.  See the License for the
# specific language governing permissions and limitations
# under the License.
"""Exceptions used by Airflow."""

# Native callbacks are supplied by the PyO3 module initializer.
# ruff: noqa: F821
from __future__ import annotations

from http import HTTPStatus
from typing import TYPE_CHECKING, NamedTuple

if TYPE_CHECKING:
    from airflow.models import DagRun

# Re exporting AirflowConfigException from shared configuration
from airflow._shared.configuration.exceptions import (
    AirflowConfigException as AirflowConfigException,
)
from airflow.sdk.exceptions import (
    AirflowException as AirflowException,
)
from airflow.sdk.exceptions import (
    AirflowNotFoundException as AirflowNotFoundException,
)
from airflow.sdk.exceptions import (
    AirflowOptionalProviderFeatureException as AirflowOptionalProviderFeatureException,
)
from airflow.sdk.exceptions import (
    AirflowRescheduleException as AirflowRescheduleException,
)
from airflow.sdk.exceptions import (
    AirflowTimetableInvalid as AirflowTimetableInvalid,
)
from airflow.sdk.exceptions import (
    NodeNotFound as NodeNotFound,
)
from airflow.sdk.exceptions import (
    ParamValidationError as ParamValidationError,
)
from airflow.sdk.exceptions import (
    TaskNotFound as TaskNotFound,
)


class AirflowBadRequest(AirflowException):
    """Raise when the application or server cannot handle the request."""

    status_code = HTTPStatus.BAD_REQUEST


class InvalidStatsNameException(AirflowException):
    """Raise when name of the stats is invalid."""


class AirflowInternalRuntimeError(BaseException):
    """
    Airflow Internal runtime error.

    Indicates that something really terrible happens during the Airflow execution.

    :meta private:
    """


class AirflowDagDuplicatedIdException(AirflowException):
    """Raise when a DAG's ID is already used by another DAG."""

    def __init__(self, dag_id: str, incoming: str, existing: str) -> None:
        super().__init__(dag_id, incoming, existing)
        _set_fields(self, dag_id=dag_id, incoming=incoming, existing=existing)

    def __str__(self) -> str:
        return _duplicate_dag_message(self)


class AirflowClusterPolicyViolation(AirflowException):
    """Raise when there is a violation of a Cluster Policy in DAG definition."""


class AirflowClusterPolicySkipDag(AirflowException):
    """Raise when skipping dag is needed in Cluster Policy."""


class AirflowClusterPolicyError(AirflowException):
    """Raise for a Cluster Policy other than AirflowClusterPolicyViolation or AirflowClusterPolicySkipDag."""


class DagNotFound(AirflowNotFoundException):
    """Raise when a DAG is not available in the system."""


class DagCodeNotFound(AirflowNotFoundException):
    """Raise when a DAG code is not available in the system."""


class DagRunNotFound(AirflowNotFoundException):
    """Raise when a DAG Run is not available in the system."""


class DagVersionNotFound(AirflowNotFoundException):
    """Raised when a requested DagVersion is not found."""


class DagNotPartitionedError(ValueError):
    """Raise when a partition_key is supplied for a Dag that is not partitioned."""


class InvalidPartitionKeyError(ValueError):
    """
    Raise when a partition_key value is invalid.

    1. empty or exceeds the maximum allowed length
    2. cannot be decoded to a partition_date by the timetable
    """


class DagRunAlreadyExists(AirflowBadRequest):
    """Raise when creating a DAG run for DAG which already has DAG run entry."""

    def __init__(self, dag_run: DagRun) -> None:
        super().__init__(_duplicate_run_message(dag_run))
        self.dag_run = dag_run

    def serialize(self):
        # Note the DagRun object will be detached here and fails serialization, we need to create a new one
        from airflow.models import DagRun

        dag_run = DagRun(
            state=self.dag_run.state,
            dag_id=self.dag_run.dag_id,
            run_id=self.dag_run.run_id,
            run_type=self.dag_run.run_type,
        )
        dag_run.id = self.dag_run.id
        return (
            _exception_path(self),
            (),
            {"dag_run": dag_run},
        )


class SerializationError(AirflowException):
    """A problem occurred when trying to serialize something."""


class TaskInstanceNotFound(AirflowNotFoundException):
    """Raise when a task instance is not available in the system."""


class NotMapped(Exception):
    """Raise if a task is neither mapped nor has any parent mapped groups."""


class PoolNotFound(AirflowNotFoundException):
    """Raise when a Pool is not available in the system."""


class FileSyntaxError(NamedTuple):
    """Information about a single error in a file."""

    line_no: int | None
    message: str

    def __str__(self):
        return _syntax_message(self)


class AirflowFileParseException(AirflowException):
    """
    Raises when connection or variable file can not be parsed.

    :param msg: The human-readable description of the exception
    :param file_path: A processed file that contains errors
    :param parse_errors: File syntax errors
    """

    def __init__(
        self, msg: str, file_path: str, parse_errors: list[FileSyntaxError]
    ) -> None:
        super().__init__(msg)
        _set_fields(self, msg=msg, file_path=file_path, parse_errors=parse_errors)

    def __str__(self):
        from airflow.utils.code_utils import prepare_code_snippet
        from airflow.utils.platform import is_tty

        return _parse_message(self, is_tty, prepare_code_snippet)


class AirflowUnsupportedFileTypeException(AirflowException):
    """Raise when a file type is not supported."""


class ConnectionNotUnique(AirflowException):
    """Raise when multiple values are found for the same connection ID."""


class VariableNotUnique(AirflowException):
    """Raise when multiple values are found for the same variable name."""


# The try/except handling is needed after we moved all k8s classes to cncf.kubernetes provider
# These two exceptions are used internally by Kubernetes Executor but also by PodGenerator, so we need
# to leave them here in case older version of cncf.kubernetes provider is used to run KubernetesPodOperator
# and it raises one of those exceptions. The code should be backwards compatible even if you import
# and try/except the exception using direct imports from airflow.exceptions.
# 1) if you have old provider, both provider and pod generator will throw the "airflow.exceptions" exception.
# 2) if you have new provider, both provider and pod generator will throw the
#    "airflow.providers.cncf.kubernetes" as it will be imported here from the provider.
try:
    from airflow.providers.cncf.kubernetes.exceptions import PodMutationHookException
except ImportError:

    class PodMutationHookException(AirflowException):  # type: ignore[no-redef]
        """Raised when exception happens during Pod Mutation Hook execution."""


try:
    from airflow.providers.cncf.kubernetes.exceptions import PodReconciliationError
except ImportError:

    class PodReconciliationError(AirflowException):  # type: ignore[no-redef]
        """Raised when an error is encountered while trying to merge pod configs."""


class RemovedInAirflow4Warning(DeprecationWarning):
    """Issued for usage of deprecated features that will be removed in Airflow4."""

    deprecated_since: str | None = None
    "Indicates the airflow version that started raising this deprecation warning"


class AirflowProviderDeprecationWarning(DeprecationWarning):
    """Issued for usage of deprecated features of Airflow provider."""

    deprecated_provider_since: str | None = None
    "Indicates the provider version that started raising this deprecation warning"


class DeserializingResultError(ValueError):
    """Raised when an error is encountered while a pickling library deserializes a pickle file."""

    def __str__(self):
        return _result_error_message(self.__cause__)


class UnknownExecutorException(ValueError):
    """Raised when an attempt is made to load an executor which is not configured."""


class DeserializationError(Exception):
    """
    Raised when a Dag cannot be deserialized.

    This exception should be raised using exception chaining:
    `raise DeserializationError(dag_id) from original_exception`
    """

    def __init__(self, dag_id: str | None = None, message: str | None = None):
        self.dag_id = dag_id
        super().__init__(_deserialization_message(dag_id, message))


class DagRunTypeNotAllowed(AirflowException):
    """Raised when a Dag does not allow the requested run type."""


class AirflowClearRunningTaskException(AirflowException):
    """Raise when the user attempts to clear currently running tasks."""


def __getattr__(name: str):
    """Provide backward compatibility for moved exceptions."""
    target_path = _deprecated_target(name)

    import warnings

    from airflow import DeprecatedImportWarning
    from airflow._shared.module_loading import import_string

    warnings.warn(
        f"airflow.exceptions.{name} is deprecated and will be removed in a future version. Use {target_path} instead.",
        DeprecatedImportWarning,
        stacklevel=2,
    )
    return import_string(target_path)
