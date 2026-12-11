import multiprocessing
import os

if os.environ["SKIPMIXIN_PROBE_NATIVE"] == "True":
    from riir_airflow import _lowlevel
    from riir_airflow._bootstrap import activate

    if __name__ == "__main__":
        replacements = _lowlevel.airflow_module_replacements()
        activate(replacements)
    else:
        activate()

from airflow.providers.standard.operators.empty import EmptyOperator
from airflow.sdk import DAG, BaseOperator, TaskGroup, task_group
from airflow.sdk.bases import skipmixin
from airflow.sdk.bases.branch import BaseBranchOperator
from airflow.sdk.bases.skipmixin import SkipMixin
from airflow.sdk.exceptions import AirflowException, DownstreamTasksSkipped

if __name__ == "__main__" and os.environ["SKIPMIXIN_PROBE_NATIVE"] == "True":
    assert skipmixin is replacements["airflow.sdk.bases.skipmixin"]
assert SkipMixin is skipmixin.SkipMixin
assert issubclass(BaseBranchOperator, SkipMixin)


class ChooseGroup(BaseBranchOperator):
    def choose_branch(self, context):
        return "selected"


class Gate(BaseOperator, SkipMixin):
    inherits_from_skipmixin = True
    template_fields = ("allow",)

    def __init__(self, *, allow, **kwargs):
        super().__init__(**kwargs)
        self.allow = allow

    def execute(self, context):
        if not self.allow:
            ti = context["ti"]
            try:
                self.skip(ti=ti, tasks=iter(self.downstream_list))
            except DownstreamTasksSkipped as error:
                assert ti.map_index == -1
                assert error.tasks == ["blocked"]
                raise
            else:
                assert ti.map_index >= 0


class InvalidBranch(BaseOperator, SkipMixin):
    def execute(self, context):
        for value, prefix in [
            (3, "'branch_task_ids' must be either None"),
            ((item for item in ["selected.root", 3]), "Unable to branch"),
            ("missing", "'branch_task_ids' must contain only valid task_ids"),
        ]:
            try:
                self.skip_all_except(ti=context["ti"], branch_task_ids=value)
            except AirflowException as error:
                assert str(error).startswith(prefix), str(error)
            else:
                raise AssertionError("Invalid branch was accepted")


with DAG("skipmixin_probe", schedule=None) as dag:
    branch = ChooseGroup(task_id="branch")
    with TaskGroup("selected") as selected:
        root = EmptyOperator(task_id="root")
        leaf = EmptyOperator(task_id="leaf")
        root >> leaf
    join = EmptyOperator(task_id="join")
    rejected = EmptyOperator(task_id="rejected")
    branch >> [selected, join, rejected]
    leaf >> join

    gate = Gate(task_id="gate", allow=False)
    gate >> EmptyOperator(task_id="blocked")

    @task_group
    def mapped(allow):
        mapped_gate = Gate(task_id="gate", allow=allow)
        mapped_gate >> EmptyOperator(task_id="target")

    mapped.expand(allow=[False, True])
    InvalidBranch(task_id="invalid_branch")


if __name__ == "__main__":
    multiprocessing.set_start_method("spawn")
    result = dag.test(use_executor=True)
    assert result.state == "success", result.state
