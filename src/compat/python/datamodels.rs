//! Airflow 3.4.0 Execution API. Keep the Python classes local to RIIR until
//! the complete generated module can be installed as a unit.
use pyo3::{
    prelude::*,
    types::{PyDict, PyString},
};
use serde::{Deserialize, Serialize};

const MODULE: &str = "riir_airflow.datamodels";
pub(crate) const API_VERSION: &str = "2026-10-30";

pub(crate) fn class<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import(MODULE)?.getattr(name)
}

macro_rules! execution_enums {
    ($($name:ident { $($variant:ident : $member:ident => $wire:literal,)+ })+) => {
        $(
            #[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
            pub(crate) enum $name {
                $(#[serde(rename = $wire)] $variant,)+
            }
            impl $name {
                pub(crate) const fn as_str(self) -> &'static str {
                    match self { $(Self::$variant => $wire,)+ }
                }
            }
        )+

        pub(crate) fn install(parent: &Bound<'_, PyModule>) -> PyResult<()> {
            let py = parent.py();
            let module = PyModule::new(py, MODULE)?;
            module.add("API_VERSION", API_VERSION)?;
            let factory = py.import("enum")?.getattr("Enum")?;
            let kwargs = PyDict::new(py);
            kwargs.set_item("module", MODULE)?;
            kwargs.set_item("type", py.get_type::<PyString>())?;
            $(
                let members = PyDict::new(py);
                $(
                    members.set_item(stringify!($member), $name::$variant.as_str())?;
                )+
                module.add(stringify!($name), factory.call((stringify!($name), members), Some(&kwargs))?)?;
            )+
            py.import("sys")?.getattr("modules")?.set_item(MODULE, &module)?;
            parent.add("datamodels", module)
        }
    }
}

// InProcessExecutionAPI /openapi.json?version=2026-10-30, components.schemas.
// Member names follow the final SDK output (especially OP and TASK_GROUP).
execution_enums! {
    ConnectionTestState {
        Pending: PENDING => "pending",
        Queued: QUEUED => "queued",
        Running: RUNNING => "running",
        Success: SUCCESS => "success",
        Failed: FAILED => "failed",
    }
    DagRunState {
        Queued: QUEUED => "queued",
        Running: RUNNING => "running",
        Success: SUCCESS => "success",
        Failed: FAILED => "failed",
    }
    DagRunType {
        Backfill: BACKFILL => "backfill",
        Scheduled: SCHEDULED => "scheduled",
        Manual: MANUAL => "manual",
        OperatorTriggered: OPERATOR_TRIGGERED => "operator_triggered",
        AssetTriggered: ASSET_TRIGGERED => "asset_triggered",
        AssetMaterialization: ASSET_MATERIALIZATION => "asset_materialization",
    }
    IntermediateTIState {
        Scheduled: SCHEDULED => "scheduled",
        Queued: QUEUED => "queued",
        Restarting: RESTARTING => "restarting",
        UpForRetry: UP_FOR_RETRY => "up_for_retry",
        UpForReschedule: UP_FOR_RESCHEDULE => "up_for_reschedule",
        Deferred: DEFERRED => "deferred",
        AwaitingInput: AWAITING_INPUT => "awaiting_input",
    }
    TaskInstanceState {
        Removed: REMOVED => "removed",
        Scheduled: SCHEDULED => "scheduled",
        Queued: QUEUED => "queued",
        Running: RUNNING => "running",
        Success: SUCCESS => "success",
        Restarting: RESTARTING => "restarting",
        Failed: FAILED => "failed",
        UpForRetry: UP_FOR_RETRY => "up_for_retry",
        UpForReschedule: UP_FOR_RESCHEDULE => "up_for_reschedule",
        UpstreamFailed: UPSTREAM_FAILED => "upstream_failed",
        Skipped: SKIPPED => "skipped",
        Deferred: DEFERRED => "deferred",
        AwaitingInput: AWAITING_INPUT => "awaiting_input",
    }
    TerminalStateNonSuccess {
        Failed: FAILED => "failed",
        Skipped: SKIPPED => "skipped",
        Removed: REMOVED => "removed",
        UpstreamFailed: UPSTREAM_FAILED => "upstream_failed",
        ServerTerminated: SERVER_TERMINATED => "server_terminated",
    }
    TerminalTIState {
        Success: SUCCESS => "success",
        Failed: FAILED => "failed",
        Skipped: SKIPPED => "skipped",
        UpstreamFailed: UPSTREAM_FAILED => "upstream_failed",
        Removed: REMOVED => "removed",
    }
    WeightRule {
        Downstream: DOWNSTREAM => "downstream",
        Upstream: UPSTREAM => "upstream",
        Absolute: ABSOLUTE => "absolute",
    }
    TriggerRule {
        AllSuccess: ALL_SUCCESS => "all_success",
        AllFailed: ALL_FAILED => "all_failed",
        AllDone: ALL_DONE => "all_done",
        AllDoneMinOneSuccess: ALL_DONE_MIN_ONE_SUCCESS => "all_done_min_one_success",
        AllDoneSetupSuccess: ALL_DONE_SETUP_SUCCESS => "all_done_setup_success",
        OneSuccess: ONE_SUCCESS => "one_success",
        OneFailed: ONE_FAILED => "one_failed",
        OneDone: ONE_DONE => "one_done",
        NoneFailed: NONE_FAILED => "none_failed",
        NoneSkipped: NONE_SKIPPED => "none_skipped",
        Always: ALWAYS => "always",
        NoneFailedMinOneSuccess: NONE_FAILED_MIN_ONE_SUCCESS => "none_failed_min_one_success",
        AllSkipped: ALL_SKIPPED => "all_skipped",
    }
    DagAttributeTypes {
        Op: OP => "operator",
        TaskGroup: TASK_GROUP => "taskgroup",
    }
}
