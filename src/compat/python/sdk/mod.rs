pub(crate) mod bases;
pub(crate) mod configuration;
pub(crate) mod definitions;
pub(crate) mod exceptions;
pub(crate) mod execution_time;
pub(crate) mod importers;
pub(crate) mod io;
pub(crate) mod lineage;
pub(crate) mod log;
pub(crate) mod types;

use pyo3::prelude::*;

pub(crate) fn package(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, "airflow.sdk")?;
    module.add_function(wrap_pyfunction!(_riir_exec_module, &module)?)?;
    Ok(module)
}

#[pyfunction]
fn _riir_exec_module(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("__version__", "1.4.0")?;
    module.add_function(wrap_pyfunction!(__getattr__, module)?)?;
    Ok(())
}

#[pyfunction]
fn __getattr__(py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
    let module = match name {
        "CronDataIntervalTimetable" | "DeltaDataIntervalTimetable" => {
            py.import(definitions::timetables::interval::MODULE_PATH)?
        }
        "CronTriggerTimetable"
        | "DeltaTriggerTimetable"
        | "MultipleCronTriggerTimetable"
        | "CronPartitionTimetable" => py.import(definitions::timetables::trigger::MODULE_PATH)?,
        "BaseHook" => py.import(bases::hook::MODULE_PATH)?,
        "BaseNotifier" => py.import(bases::notifier::MODULE_PATH)?,
        "ResumableJobMixin" => py.import(bases::resumablejobmixin::MODULE_PATH)?,
        "SkipMixin" => py.import(bases::skipmixin::MODULE_PATH)?,
        "BaseBranchOperator" | "BranchMixIn" => py.import(bases::branch::MODULE_PATH)?,
        "Connection" => py.import(definitions::connection::MODULE_PATH)?,
        "Variable" => py.import(definitions::variable::MODULE_PATH)?,
        "conf" => py.import("airflow.sdk.configuration")?,
        "AsyncCallback" | "SyncCallback" => definitions::callback::module(py)?,
        "DeadlineAlert" | "DeadlineReference" | "BaseDeadlineReference" | "deadline_reference" => {
            definitions::deadline::module(py)?
        }
        "DAG" | "dag" => py.import("airflow.sdk.definitions.dag")?,
        "Param" | "ParamsDict" => py.import(definitions::param::MODULE_PATH)?,
        "ExceptionRetryPolicy" | "RetryAction" | "RetryRule" => {
            py.import(definitions::retry_policy::MODULE_PATH)?
        }
        "BaseOperator" | "BaseAsyncOperator" => py.import("airflow.sdk.bases.operator")?,
        "TriggerRule" | "WeightRule" => {
            return Ok(crate::compat::datamodels::class(py, name)?.unbind());
        }
        "task" | "task_group" | "result" | "setup" | "teardown" => {
            py.import(definitions::decorators::MODULE_PATH)?
        }
        "get_current_context" => py.import("airflow.sdk.definitions.context")?,
        "LoopDecision" => py.import("airflow.sdk.definitions.loop")?,
        "TaskGroup" => py.import(definitions::taskgroup::MODULE_PATH)?,
        "Label" | "EdgeModifier" => py.import(definitions::edges::MODULE_PATH)?,
        "AssetAlias" | "AssetRef" | "AssetAll" | "AssetAny" | "AssetWatcher" => {
            py.import("airflow.sdk.definitions.asset")?
        }
        "EventsTimetable" => py.import("airflow.sdk.definitions.timetables.events")?,
        "PartitionedAtRuntime"
        | "PartitionedAssetTimetable"
        | "AssetTriggeredTimetable"
        | "AssetOrTimeSchedule"
        | "AssetAndTimeSchedule" => py.import("airflow.sdk.definitions.timetables.assets")?,
        "AllowedKeyMapper" => py.import("airflow.sdk.definitions.partition_mappers.allowed_key")?,
        "FixedKeyMapper" => py.import("airflow.sdk.definitions.partition_mappers.fixed_key")?,
        "ChainMapper" => py.import("airflow.sdk.definitions.partition_mappers.chain")?,
        "ProductMapper" => py.import("airflow.sdk.definitions.partition_mappers.product")?,
        "IdentityMapper" => py.import("airflow.sdk.definitions.partition_mappers.identity")?,
        "RollupMapper" | "PartitionMapper" => {
            py.import("airflow.sdk.definitions.partition_mappers.base")?
        }
        "WaitForAll" | "MinimumCount" => {
            py.import("airflow.sdk.definitions.partition_mappers.wait_policy")?
        }
        "DayWindow" | "HourWindow" | "WeekWindow" | "MonthWindow" | "YearWindow"
        | "QuarterWindow" | "SegmentWindow" => {
            py.import("airflow.sdk.definitions.partition_mappers.window")?
        }
        "StartOfHourMapper"
        | "StartOfDayMapper"
        | "StartOfWeekMapper"
        | "StartOfMonthMapper"
        | "StartOfQuarterMapper"
        | "StartOfYearMapper"
        | "FanOutMapper" => py.import("airflow.sdk.definitions.partition_mappers.temporal")?,
        "Asset" | "AssetAccessControl" => py.import("airflow.sdk.definitions.asset")?,
        "XComArg" => py.import("airflow.sdk.definitions.xcom_arg")?,
        _ => return Err(pyo3::exceptions::PyAttributeError::new_err(name.to_owned())),
    };
    Ok(module.getattr(name)?.unbind())
}
