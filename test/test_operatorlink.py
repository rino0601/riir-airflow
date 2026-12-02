import subprocess
import sys

import pytest


@pytest.mark.parametrize("startup", ["upstream", "riir", "cached-sdk"])
def test_operator_link_contract(startup):
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            """
import importlib
import pickle
import sys
import warnings
from inspect import Parameter, signature

import attrs

startup = sys.argv[1]
path = "airflow.sdk.bases.operatorlink"
if startup == "cached-sdk":
    from airflow.sdk import BaseOperatorLink as original
    original_module = importlib.import_module(path)

if startup != "upstream":
    import riir_airflow.scheduler

from airflow.sdk import BaseOperator, BaseOperatorLink
from airflow.sdk.bases import operator as operator_module, operatorlink
from airflow.providers.common.compat.sdk import BaseOperatorLink as ProviderBaseOperatorLink
from airflow.providers.standard.operators.trigger_dagrun import (
    TriggerDagRunLink,
    TriggerDagRunOperator,
)
from airflow.sdk.bases.operatorlink import BaseOperatorLink as DirectBaseOperatorLink

with warnings.catch_warnings():
    warnings.simplefilter("ignore", DeprecationWarning)
    from airflow.models.baseoperatorlink import BaseOperatorLink as LegacyBaseOperatorLink

assert sys.modules[path] is importlib.import_module(path) is operatorlink
assert BaseOperatorLink is DirectBaseOperatorLink is operatorlink.BaseOperatorLink
assert BaseOperatorLink is ProviderBaseOperatorLink is LegacyBaseOperatorLink
assert BaseOperatorLink.__module__ == path
if startup == "cached-sdk":
    assert operatorlink is not original_module
    assert BaseOperatorLink is not original
assert hasattr(operatorlink, "__file__") == (startup == "upstream")
assert BaseOperator is operator_module.BaseOperator
assert operator_module.__file__.endswith("/airflow/sdk/bases/operator.py")

parameter = signature(BaseOperatorLink.get_link).parameters["ti_key"]
assert parameter.kind == Parameter.KEYWORD_ONLY
assert parameter.default is Parameter.empty
assert BaseOperatorLink.operators == []

class MissingGetLink(BaseOperatorLink):
    name = "Report"

class MissingName(BaseOperatorLink):
    def get_link(self, operator, *, ti_key):
        return "https://example.test/report"

for abstract_type in (BaseOperatorLink, MissingGetLink, MissingName):
    try:
        abstract_type()
    except TypeError:
        pass
    else:
        raise AssertionError(f"{abstract_type} must be abstract")

@attrs.define
class ReportLink(BaseOperatorLink):
    prefix: str
    name = "Report"
    operators = [TriggerDagRunOperator]

    def get_link(self, operator, *, ti_key):
        return f"{self.prefix}/{operator.task_id}/{ti_key}"

class CustomKeyLink(ReportLink):
    @property
    def xcom_key(self):
        return "custom_key"

operator = TriggerDagRunOperator(task_id="trigger", trigger_dag_id="target")
link = ReportLink("https://example.test")
assert link.name == "Report"
assert link.operators == [TriggerDagRunOperator]
assert BaseOperatorLink.operators == []
assert link.get_link(operator, ti_key="run") == "https://example.test/trigger/run"
assert link.xcom_key == "_link_ReportLink"
assert attrs.asdict(link) == {"prefix": "https://example.test"}
assert pickle.loads(pickle.dumps(link)) == link
assert CustomKeyLink(link.prefix).xcom_key == "custom_key"

provider_link, = operator.operator_extra_links
assert isinstance(provider_link, BaseOperatorLink)
assert type(provider_link) is TriggerDagRunLink
assert provider_link.name == "Triggered DAG"
assert provider_link.xcom_key == "_link_TriggerDagRunLink"
""",
            startup,
        ],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
