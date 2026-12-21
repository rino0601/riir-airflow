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
import copy
import importlib
import pickle
import sys
import warnings
import weakref
from inspect import Parameter, signature

import attrs

startup = sys.argv[1]
path = "airflow.sdk.bases.operatorlink"
if startup == "cached-sdk":
    from airflow.sdk import BaseOperatorLink

if startup != "upstream":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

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
assert BaseOperator is operator_module.BaseOperator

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
assert not signature(TriggerDagRunLink).parameters
assert repr(provider_link) == "TriggerDagRunLink()"
assert provider_link == TriggerDagRunLink()
assert copy.replace(provider_link) == provider_link
provider_link.transient = True
restored = pickle.loads(pickle.dumps(provider_link))
assert restored == provider_link and not hasattr(restored, "transient")

class SlottedLink(BaseOperatorLink):
    __slots__ = ()
    name = "Report"

    def get_link(self, operator, *, ti_key):
        return "https://example.test/report"

slotted = SlottedLink()
assert weakref.ref(slotted)() is slotted
assert not hasattr(slotted, "__dict__")
assert slotted != provider_link
for invalid in (lambda: hash(slotted), lambda: SlottedLink("x"), lambda: SlottedLink(name="x")):
    try:
        invalid()
    except TypeError:
        pass
    else:
        raise AssertionError("Expected TypeError")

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
