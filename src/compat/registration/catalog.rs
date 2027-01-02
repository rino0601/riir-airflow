// The same declarations drive PyO3 registration and the offline check.
// Each factory is followed by its registered prerequisites and unported imports.
// Keep construction order independent of the execution order.
macro_rules! catalog {
    ($add:ident, $standalone:ident) => {{
        $add!(importers::register_group => {
            "airflow.sdk.importers" => &["airflow.sdk.importers.base", "airflow.sdk.importers.python_importer", "airflow.sdk.importers.zip_importer"], &[];
            "airflow.sdk.importers.base" => &[], &[];
            "airflow.sdk.importers.python_importer" => &["airflow.sdk.importers.base"], &[];
            "airflow.sdk.importers.zip_importer" => &["airflow.sdk.importers.base"], &[];
        });
        $add!(super::python::configuration::register => {
            "airflow.configuration" => &["airflow.exceptions"], &[];
        });
        $add!(super::python::sdk::configuration::register => {
            "airflow.sdk.configuration" => &["airflow.sdk.exceptions"], &[];
        });
        $add!(base_executor::module, "airflow.executors.base_executor" =>
            &[],
            &["airflow.executors.workloads",
              "airflow.executors.executor_loader",
              "airflow.utils.log.logging_mixin"]);
        $add!(base_secrets::module, "airflow.secrets.base_secrets" => &[], &[]);
        $add!(plugins_manager::module, "airflow.plugins_manager" => &[], &[]);
        $add!(policies::module, "airflow.policies" => &[], &[]);
        $add!(retry_policy::module, "airflow.sdk.definitions.retry_policy" => &[], &[]);
        $add!(dag::module, "airflow.sdk.definitions.dag" => &[], &[]);
        $add!(callback::module, "airflow.sdk.definitions.callback" => &[], &[]);
        $add!(deadline::module, "airflow.sdk.definitions.deadline" =>
            &["airflow.sdk.exceptions",
              "airflow.sdk.definitions.variable",
              "airflow.sdk.definitions.callback"], &[]);
        $add!(edges::module, "airflow.sdk.definitions.edges" => &["airflow.sdk.definitions.param"], &[]);
        $add!(context::module, "airflow.sdk.definitions.context" => &[], &[]);
        $add!(execution_context::module, "airflow.sdk.execution_time.context" => &[], &[]);
        $add!(hooks::module, "airflow.hooks.base" => &[], &[]);
        $add!(hook::module, "airflow.sdk.bases.hook" => &[], &[]);
        $add!(notifier::module, "airflow.sdk.bases.notifier" =>
            &[],
            &[]);
        $add!(operatorlink::module, "airflow.sdk.bases.operatorlink" => &[], &[]);
        $add!(state::module, "airflow.utils.state" => &[], &[]);
        $add!(timetable::module, "airflow.sdk.bases.timetable" => &[], &[]);
        $add!(timetables::interval::module, "airflow.sdk.definitions.timetables.interval" =>
            &["airflow.sdk.bases.timetable"],
            &[]);
        $add!(timetables::trigger::module, "airflow.sdk.definitions.timetables.trigger" =>
            &["airflow.sdk.bases.timetable"],
            &[]);
        $add!(partition_mappers::allowed_key::module, "airflow.sdk.definitions.partition_mappers.allowed_key" => &["airflow.sdk.definitions.partition_mappers.base"], &[]);
        $add!(partition_mappers::fixed_key::module, "airflow.sdk.definitions.partition_mappers.fixed_key" => &["airflow.sdk.definitions.partition_mappers.base"], &[]);
        $add!(partition_mappers::temporal::module, "airflow.sdk.definitions.partition_mappers.temporal" => &["airflow.sdk.definitions.partition_mappers.base"], &[]);
        $add!(timetables::events::module, "airflow.sdk.definitions.timetables.events" => &["airflow.sdk.bases.timetable"], &[]);
        $add!(partition_mappers::product::module, "airflow.sdk.definitions.partition_mappers.product" => &["airflow.sdk.definitions.partition_mappers.base"], &[]);
        $add!(timetables::assets::module, "airflow.sdk.definitions.timetables.assets" =>
            &["airflow.sdk.bases.timetable",
              "airflow.sdk.definitions.partition_mappers.identity",
              "airflow.sdk.definitions.asset"],
            &[]);
        $add!(core_timetable::module, "airflow.timetables.base" =>
            &[],
            if $standalone { &[] } else { &["airflow.serialization.definitions.assets"] });
        $add!(wait_policy::module, "airflow.sdk.definitions.partition_mappers.wait_policy" => &[], &[]);
        $add!(window::module, "airflow.sdk.definitions.partition_mappers.window" => &[], &[]);
        $add!(partition_mapper::module, "airflow.sdk.definitions.partition_mappers.base" =>
            &["airflow.sdk.definitions.partition_mappers.wait_policy"],
            &[]);
        $add!(identity_mapper::module, "airflow.sdk.definitions.partition_mappers.identity" =>
            &["airflow.sdk.definitions.partition_mappers.base"],
            &[]);
        $add!(chain_mapper::module, "airflow.sdk.definitions.partition_mappers.chain" =>
            &["airflow.sdk.definitions.partition_mappers.base"],
            &[]);
        $add!(triggers::module, "airflow.triggers.base" =>
            &["airflow.utils.state"],
            &[]);
        $add!(connection::module, "airflow.sdk.definitions.connection" => &[], &[]);
        $add!(variable::module, "airflow.sdk.definitions.variable" =>
            &["airflow.sdk.definitions.param"], &[]);
        $add!(xcom::module, "airflow.sdk.bases.xcom" => &[], &[]);
        $add!(sdk_types::module, "airflow.sdk.types" =>
            &["airflow.sdk.bases.xcom", "airflow.sdk.definitions.param"], &[]);
        $add!(xcom_backend::module, "airflow.sdk.execution_time.xcom" =>
            &["airflow.sdk.bases.xcom"],
            &[]);
        $add!(super::python::listeners::module, "airflow.listeners" => &[], &[]);
        $add!(listener::module, "airflow.listeners.listener" => &[], &[]);
        $add!(asset::module, "airflow.sdk.definitions.asset" => &[], &[]);
        $add!(asset::decorators::module, "airflow.sdk.definitions.asset.decorators" =>
            &["airflow.sdk.definitions.asset"],
            &[]);
        $add!(resumablejobmixin::module, "airflow.sdk.bases.resumablejobmixin" =>
            &[],
            &[]);
        $add!(branch::module, "airflow.sdk.bases.branch" =>
            &["airflow.sdk.bases.operator",
              "airflow.sdk.bases.skipmixin"],
            &[]);
        $add!(sensor::module, "airflow.sdk.bases.sensor" => &["airflow.sdk.bases.operator"], &[]);
        $add!(skipmixin::module, "airflow.sdk.bases.skipmixin" =>
            &[],
            &[]);
        // TriggerRule comes from the native SDK root only in standalone mode.
        $add!(sdk_exceptions::module, "airflow.sdk.exceptions" =>
            if $standalone { &["airflow.sdk"] } else { &[] },
            if $standalone { &[] } else { &["airflow.sdk"] });
        $add!(core_exceptions::module, "airflow.exceptions" => &["airflow.sdk.exceptions"], &[]);
        $add!(io_path::module, "airflow.sdk.io.path" => &[], &["airflow.sdk.io.store"]);
        $add!(lineage::module, "airflow.sdk.lineage" =>
            &[],
            &[]);
        $add!(lineage::legacy_module, "airflow.lineage" => &[], &[]);
        // Share SDK sentinels and mixins with all consumers through Param initialization.
        $add!(param::module, "airflow.sdk.definitions.param" =>
            &[],
            if $standalone { &[] } else { &["airflow.sdk.definitions._internal.types"] });
        $add!(base_auth_manager::module, "airflow.api_fastapi.auth.managers.base_auth_manager" =>
            &[],
            &["airflow.api_fastapi.auth.managers.models.base_user",
              "airflow.utils.log.logging_mixin"]);
        $add!(xcom_arg::module, "airflow.sdk.definitions.xcom_arg" =>
            &["airflow.sdk.definitions.param"], &[]);
        $add!(operator::module, "airflow.sdk.bases.operator" =>
            &["airflow.sdk.configuration", "airflow.sdk.definitions.param"],
            if $standalone { &[] } else { &["airflow.sdk"] });
        $add!(mappedoperator::module, "airflow.sdk.definitions.mappedoperator" =>
            &["airflow.sdk.bases.operator"], &[]);
        $add!(decorator::module, "airflow.sdk.bases.decorator" =>
            &["airflow.sdk.bases.operator",
              "airflow.sdk.definitions.mappedoperator"],
            &[]);
        $add!(loop_definition::module, "airflow.sdk.definitions.loop" => &[], &[]);
        $add!(taskgroup::module, "airflow.sdk.definitions.taskgroup" => &["airflow.sdk.definitions.param"], &[]);
        // Legacy __getattr__ redirects are resolved only on attribute access.
        $add!(decorators::register_legacy => {
            "airflow.decorators" => &[], &[];
            "airflow.decorators.base" => &[], &[];
        });
        $add!(decorators::condition::module, "airflow.sdk.definitions.decorators.condition" => &[], &[]);
        $add!(decorators::setup_teardown::module, "airflow.sdk.definitions.decorators.setup_teardown" => &[], &[]);
        $add!(decorators::task_group::module, "airflow.sdk.definitions.decorators.task_group" =>
            &["airflow.sdk.definitions.taskgroup",
              "airflow.sdk.bases.decorator"],
            &[]);
        $add!(decorators::module, "airflow.sdk.definitions.decorators" =>
            &["airflow.sdk.bases.decorator",
              "airflow.sdk.definitions.dag",
              "airflow.sdk.definitions.decorators.condition",
              "airflow.sdk.definitions.decorators.setup_teardown",
              "airflow.sdk.definitions.decorators.task_group"],
            &[]);
        $add!(detect);
        if $standalone {
            $add!(super::python::package, "airflow" => &["airflow.configuration"], &[]);
            $add!(super::python::dag_processing::module, "airflow.dag_processing" => &[], &[]);
            $add!(super::python::dag_processing::bundles::module, "airflow.dag_processing.bundles" => &[], &[]);
            $add!(super::python::dag_processing::bundles::base::module, "airflow.dag_processing.bundles.base" => &["airflow.configuration"], &[]);
            $add!(super::python::sdk::package, "airflow.sdk" => &[], &[]);
            $add!(super::python::sdk::log::module, "airflow.sdk.log" => &[], &[]);
        } else {
            $add!(super::providers_discovery::register => {
                "airflow._shared.providers_discovery" => &[], &["airflow._shared.providers_discovery.providers_discovery"];
                "airflow.sdk._shared.providers_discovery" => &[], &["airflow.sdk._shared.providers_discovery.providers_discovery"];
            });
        }
    }};
}
pub(super) use catalog;

use crate::module_init::Module;

pub(crate) fn declarations(standalone: bool) -> Vec<Module> {
    let mut modules = Vec::new();
    macro_rules! declare {
        (detect) => {};
        ($factory:path => { $($name:literal => $requires:expr, $upstream:expr;)* }) => {
            $(declare!($factory, $name => $requires, $upstream);)*
        };
        ($factory:path, $name:literal => $requires:expr, $upstream:expr) => {
            modules.push(Module { name: $name, requires: $requires, upstream: $upstream });
        };
    }
    self::catalog!(declare, standalone);
    modules
}
