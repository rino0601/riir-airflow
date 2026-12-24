//! Startup and core reads share one live parser, including runtime mutations.
//! Rust orders sources. Core and provider defaults remain separate from explicit overrides.
use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    types::{PyBool, PyDict, PyList, PyTuple},
};

const MODULE: &str = "airflow.configuration";
// Configuration data from Apache Airflow 3.4.0, including its option renames.
const RENAMES: &[(&str, &str, &str, &str, &str)] = &[
    (
        "dag_processor",
        "dag_file_processor_timeout",
        "core",
        "dag_file_processor_timeout",
        "3.0",
    ),
    (
        "dag_processor",
        "refresh_interval",
        "scheduler",
        "dag_dir_list_interval",
        "3.0",
    ),
    ("api", "base_url", "webserver", "base_url", "3.0"),
    ("api", "host", "webserver", "web_server_host", "3.0"),
    ("api", "port", "webserver", "web_server_port", "3.0"),
    ("api", "workers", "webserver", "workers", "3.0"),
    (
        "api",
        "worker_timeout",
        "webserver",
        "web_server_worker_timeout",
        "3.0",
    ),
    ("api", "ssl_cert", "webserver", "web_server_ssl_cert", "3.0"),
    ("api", "ssl_key", "webserver", "web_server_ssl_key", "3.0"),
    (
        "api",
        "access_logfile",
        "webserver",
        "access_logfile",
        "3.0",
    ),
    (
        "triggerer",
        "capacity",
        "triggerer",
        "default_capacity",
        "3.0",
    ),
    (
        "api",
        "expose_config",
        "webserver",
        "expose_config",
        "3.0.1",
    ),
    (
        "fab",
        "access_denied_message",
        "webserver",
        "access_denied_message",
        "3.0.2",
    ),
    (
        "fab",
        "expose_hostname",
        "webserver",
        "expose_hostname",
        "3.0.2",
    ),
    ("fab", "navbar_color", "webserver", "navbar_color", "3.0.2"),
    (
        "fab",
        "navbar_text_color",
        "webserver",
        "navbar_text_color",
        "3.0.2",
    ),
    (
        "fab",
        "navbar_hover_color",
        "webserver",
        "navbar_hover_color",
        "3.0.2",
    ),
    (
        "fab",
        "navbar_text_hover_color",
        "webserver",
        "navbar_text_hover_color",
        "3.0.2",
    ),
    ("api", "secret_key", "webserver", "secret_key", "3.0.2"),
    (
        "api",
        "enable_swagger_ui",
        "webserver",
        "enable_swagger_ui",
        "3.0.2",
    ),
    (
        "dag_processor",
        "parsing_pre_import_modules",
        "scheduler",
        "parsing_pre_import_modules",
        "3.0.4",
    ),
    (
        "api",
        "grid_view_sorting_order",
        "webserver",
        "grid_view_sorting_order",
        "3.1.0",
    ),
    (
        "api",
        "log_fetch_timeout_sec",
        "webserver",
        "log_fetch_timeout_sec",
        "3.1.0",
    ),
    (
        "api",
        "hide_paused_dags_by_default",
        "webserver",
        "hide_paused_dags_by_default",
        "3.1.0",
    ),
    (
        "core",
        "num_dag_runs_to_retain_rendered_fields",
        "core",
        "max_num_rendered_ti_fields_per_task",
        "3.2.0",
    ),
    ("api", "page_size", "webserver", "page_size", "3.1.0"),
    ("api", "default_wrap", "webserver", "default_wrap", "3.1.0"),
    (
        "api",
        "auto_refresh_interval",
        "webserver",
        "auto_refresh_interval",
        "3.1.0",
    ),
    (
        "api",
        "require_confirmation_dag_change",
        "webserver",
        "require_confirmation_dag_change",
        "3.1.0",
    ),
    (
        "api",
        "instance_name",
        "webserver",
        "instance_name",
        "3.1.0",
    ),
    ("api", "log_config", "api", "access_logfile", "3.1.0"),
    (
        "scheduler",
        "ti_metrics_interval",
        "scheduler",
        "running_metrics_interval",
        "3.2.0",
    ),
    ("api", "fallback_page_limit", "api", "page_size", "3.2.0"),
    (
        "workers",
        "missing_dag_retries",
        "workers",
        "missing_dag_retires",
        "3.1.8",
    ),
    (
        "core",
        "execution_api_server_url",
        "workers",
        "execution_api_server_url",
        "3.0",
    ),
    (
        "database",
        "sql_alchemy_conn",
        "core",
        "sql_alchemy_conn",
        "3.0",
    ),
];

pub(in crate::compat) fn register(
    modules: &Bound<'_, PyDict>,
    loaded: &Bound<'_, PyAny>,
) -> PyResult<()> {
    // An embedding application may already hold references to a live conf.
    if loaded.contains(MODULE)? {
        return Ok(());
    }
    // Keep the exceptions child importable without running the upstream
    // package initializer, which eagerly imports its parser.
    let package = "airflow._shared.configuration";
    if !loaded.contains(package)? {
        let shared = PyModule::new(modules.py(), package)?;
        shared.add_function(wrap_pyfunction!(_riir_exec_module, &shared)?)?;
        modules.set_item(package, shared)?;
    }
    let m = PyModule::new(modules.py(), MODULE)?;
    m.add_function(wrap_pyfunction!(_riir_exec_module, &m)?)?;
    m.add_function(wrap_pyfunction!(get_airflow_home, &m)?)?;
    m.add_function(wrap_pyfunction!(get_airflow_config, &m)?)?;
    m.add_function(wrap_pyfunction!(create_default_config_parser, &m)?)?;
    m.add_function(wrap_pyfunction!(initialize_secrets_backends, &m)?)?;
    m.add_function(wrap_pyfunction!(ensure_secrets_loaded, &m)?)?;
    m.add_function(wrap_pyfunction!(get_custom_secret_backend, &m)?)?;
    m.add_function(wrap_pyfunction!(initialize_auth_manager, &m)?)?;
    modules.set_item(MODULE, m)
}

#[pyfunction]
fn get_airflow_home(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    expand(
        py.import("os")?
            .getattr("environ")?
            .call_method1("get", ("AIRFLOW_HOME", "~/airflow"))?,
    )
}

#[pyfunction]
fn get_airflow_config<'py>(
    py: Python<'py>,
    airflow_home: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let path = py
        .import("os")?
        .getattr("environ")?
        .call_method1("get", ("AIRFLOW_CONFIG",))?;
    if path.is_none() {
        py.import("os.path")?
            .call_method1("join", (airflow_home, "airflow.cfg"))
    } else {
        expand(path)
    }
}

fn random_key(py: Python<'_>, size: usize) -> PyResult<Bound<'_, PyAny>> {
    // Fernet keys use 32 random bytes encoded with URL-safe base64.
    let bytes = py.import("os")?.call_method1("urandom", (size,))?;
    py.import("base64")?
        .call_method1(
            if size == 32 {
                "urlsafe_b64encode"
            } else {
                "b64encode"
            },
            (bytes,),
        )?
        .call_method0("decode")
}

fn variables(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    let m = py.import(MODULE)?;
    let vars = PyDict::new(py);
    for name in [
        "AIRFLOW_HOME",
        "AIRFLOW_CONFIG",
        "SECRET_KEY",
        "TEST_DAGS_FOLDER",
        "TEST_PLUGINS_FOLDER",
    ] {
        vars.set_item(name, m.getattr(name)?)?;
    }
    vars.set_item("FERNET_KEY", "")?;
    vars.set_item("JWT_SECRET_KEY", "")?;
    Ok(vars)
}

#[pyfunction]
fn create_default_config_parser<'py>(
    py: Python<'py>,
    configuration_description: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let defaults = py
        .import("configparser")?
        .getattr("ConfigParser")?
        .call0()?;
    let vars = variables(py)?;
    for (section, desc) in configuration_description.cast::<PyDict>()?.iter() {
        defaults.call_method1("add_section", (&section,))?;
        for (key, opt) in desc.get_item("options")?.cast::<PyDict>()?.iter() {
            let value = opt.get_item("default")?;
            if value.is_none()
                || flag(&opt, "version_deprecated")?
                || flag(&opt, "deprecation_reason")?
            {
                continue;
            }
            let mut rendered = value.str()?.into_any();
            if value.is_instance_of::<pyo3::types::PyString>() && !flag(&opt, "is_template")? {
                match value.call_method("format", (), Some(&vars)) {
                    Ok(v) => rendered = v,
                    Err(e)
                        if e.is_instance_of::<pyo3::exceptions::PyKeyError>(py)
                            || e.is_instance_of::<PyValueError>(py) => {}
                    Err(e) => return Err(e),
                }
            }
            defaults.call_method1("set", (&section, key, rendered))?;
        }
    }
    Ok(defaults)
}

#[pyfunction(signature=(parser,default_config=None,*args,**kwargs))]
fn init_parser(
    py: Python<'_>,
    parser: &Bound<'_, PyAny>,
    default_config: Option<&str>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let yaml = include_str!("../config/config.yml");
    let description = py
        .import("airflow.utils.yaml")?
        .call_method1("safe_load", (yaml,))?;
    let defaults = create_default_config_parser(py, &description)?;
    let base = base_parser(py)?;
    let params = PyTuple::new(py, [parser])?;
    base.getattr("__init__")?
        .call(params.add(args)?.cast_into::<PyTuple>()?, kwargs)?;
    parser.setattr("_configuration_description", description)?;
    parser.setattr("_default_values", &defaults)?;
    parser.setattr("_use_providers_configuration", true)?;
    parser.setattr("_suppress_future_warnings", false)?;
    parser.setattr("upgraded_values", PyDict::new(py))?;
    let cfg = base.call0()?;
    cfg.call_method1(
        "read_string",
        (include_str!(
            "../config/provider_config_fallback_defaults.cfg"
        ),),
    )?;
    parser.setattr("_provider_cfg_config_fallback_default_values", cfg)?;
    if let Some(config) = default_config {
        let extra = base.call0()?;
        extra.call_method1("read_string", (config,))?;
        for s in extra.call_method0("sections")?.extract::<Vec<String>>()? {
            for item in extra.call_method1("items", (&s,))?.try_iter()? {
                let (key, value) = item?.extract::<(String, String)>()?;
                if value.contains('{') && !is_template(parser, &s, &key)? {
                    return Err(config_error(py,"The string config passed as default contains variables. This is not supported.".into())?);
                }
            }
        }
        defaults.call_method1("read_string", (config,))?;
    }
    let deprecated = PyDict::new(py);
    let re = py.import("re")?;
    let logging = parser.call_method1("get_default_value", ("logging", "log_filename_template"))?;
    for (section, key, old, new) in [
        (
            "core",
            "executor",
            "SequentialExecutor",
            "LocalExecutor".into_pyobject(py)?.into_any(),
        ),
        (
            "logging",
            "log_filename_template",
            "dag_id={{ ti.dag_id }}/run_id={{ ti.run_id }}/task_id={{ ti.task_id }}/{% if ti.map_index >= 0 %}map_index={{ ti.map_index }}/{% endif %}attempt={{ try_number }}.log",
            logging,
        ),
    ] {
        let replacements = PyDict::new(py);
        let pattern = re.call_method1("compile", (re.call_method1("escape", (old,))?,))?;
        replacements.set_item(key, (pattern, new))?;
        deprecated.set_item(section, replacements)?;
    }
    parser.setattr("deprecated_values", deprecated)?;
    parser.setattr("is_validated", false)
}

#[pyfunction]
fn load_test_config(py: Python<'_>, parser: &Bound<'_, PyAny>) -> PyResult<()> {
    let contents = include_str!("../config/unit_tests.cfg");
    for section in parser.call_method0("sections")?.try_iter()? {
        parser.call_method1("remove_section", (section?,))?;
    }
    parser.call_method1("read_string", (contents,))?;
    let vars = variables(py)?;
    vars.set_item("FERNET_KEY", random_key(py, 32)?)?;
    vars.set_item("JWT_SECRET_KEY", random_key(py, 16)?)?;
    for section in parser.call_method0("sections")?.try_iter()? {
        let section = section?;
        for item in parser.call_method1("items", (&section,))?.try_iter()? {
            let (key, value) = item?.extract::<(String, Bound<'_, PyAny>)>()?;
            if !value.is_none()
                && !parser
                    .call_method1("is_template", (&section, &key))?
                    .is_truthy()?
            {
                parser.call_method1(
                    "set",
                    (&section, key, value.call_method("format", (), Some(&vars))?),
                )?;
            }
        }
    }
    Ok(())
}

#[pyfunction]
fn _riir_exec_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    if m.name()?.eq("airflow._shared.configuration") {
        m.add(
            "AirflowConfigException",
            py.import("airflow._shared.configuration.exceptions")?
                .getattr("AirflowConfigException")?,
        )?;
        return Ok(());
    }
    let home = get_airflow_home(py)?;
    let path = get_airflow_config(py, &home)?;
    m.add("AIRFLOW_HOME", &home)?;
    m.add("AIRFLOW_CONFIG", &path)?;
    m.add("SECRET_KEY", random_key(py, 16)?)?;
    for (name, folder) in [
        ("TEST_DAGS_FOLDER", "dags"),
        ("TEST_PLUGINS_FOLDER", "plugins"),
    ] {
        m.add(
            name,
            py.import("os.path")?
                .call_method1("join", (&home, folder))?,
        )?;
    }
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE)?;
    namespace.set_item(
        "_missing",
        py.import("builtins")?.getattr("object")?.call0()?,
    )?;
    namespace.set_item(
        "optionxform",
        py.import("builtins")?
            .getattr("staticmethod")?
            .call1((wrap_pyfunction!(optionxform, m)?,))?,
    )?;
    let method = py.import("functools")?.getattr("partialmethod")?;
    for (name, function) in [
        ("get_default_value", wrap_pyfunction!(get_default_value, m)?),
        ("has_option", wrap_pyfunction!(has_option, m)?),
        ("getimport", wrap_pyfunction!(getimport, m)?),
        ("getjson", wrap_pyfunction!(getjson, m)?),
        ("getlist", wrap_pyfunction!(getlist, m)?),
        ("is_template", wrap_pyfunction!(is_template, m)?),
        (
            "is_sensitive_option",
            wrap_pyfunction!(is_sensitive_option, m)?,
        ),
        (
            "get_mandatory_value",
            wrap_pyfunction!(get_mandatory_value, m)?,
        ),
        (
            "get_mandatory_list_value",
            wrap_pyfunction!(get_mandatory_list_value, m)?,
        ),
        ("getenum", wrap_pyfunction!(getenum, m)?),
        ("getenumlist", wrap_pyfunction!(getenumlist, m)?),
        ("gettimedelta", wrap_pyfunction!(gettimedelta, m)?),
        ("getsection", wrap_pyfunction!(getsection, m)?),
        (
            "get_sections_including_defaults",
            wrap_pyfunction!(get_sections_including_defaults, m)?,
        ),
        (
            "get_options_including_defaults",
            wrap_pyfunction!(get_options_including_defaults, m)?,
        ),
        ("invalidate_cache", wrap_pyfunction!(invalidate_cache, m)?),
        (
            "restore_core_default_configuration",
            wrap_pyfunction!(restore_core_default_configuration, m)?,
        ),
        (
            "load_providers_configuration",
            wrap_pyfunction!(load_providers_configuration, m)?,
        ),
        (
            "make_sure_configuration_loaded",
            wrap_pyfunction!(make_sure_configuration_loaded, m)?,
        ),
        (
            "suppress_future_warnings",
            wrap_pyfunction!(suppress_future_warnings, m)?,
        ),
        ("as_dict", wrap_pyfunction!(as_dict, m)?),
        ("write", wrap_pyfunction!(write, m)?),
        (
            "get_from_provider_cfg_config_fallback_defaults",
            wrap_pyfunction!(get_from_provider_cfg_config_fallback_defaults, m)?,
        ),
        (
            "get_from_provider_metadata_config_fallback_defaults",
            wrap_pyfunction!(get_from_provider_metadata_config_fallback_defaults, m)?,
        ),
        ("get", wrap_pyfunction!(get, m)?),
        ("set", wrap_pyfunction!(set, m)?),
        ("remove_option", wrap_pyfunction!(remove_option, m)?),
        ("getboolean", wrap_pyfunction!(getboolean, m)?),
        ("getint", wrap_pyfunction!(getint, m)?),
        ("getfloat", wrap_pyfunction!(getfloat, m)?),
        ("validate", wrap_pyfunction!(validate, m)?),
        ("__init__", wrap_pyfunction!(init_parser, m)?),
        ("load_test_config", wrap_pyfunction!(load_test_config, m)?),
        ("mask_secrets", wrap_pyfunction!(mask_secrets, m)?),
    ] {
        namespace.set_item(name, method.call1((function,))?)?;
    }
    let base = base_parser(py)?;
    let aliases = PyDict::new(py);
    for &(s, k, os, ok, v) in RENAMES {
        aliases.set_item((s, k), (os, ok, v))?;
    }
    namespace.set_item("deprecated_options", aliases)?;
    namespace.set_item("deprecated_sections", PyDict::new(py))?;
    for (name, function) in [
        (
            "inversed_deprecated_options",
            wrap_pyfunction!(inversed_deprecated_options, m)?,
        ),
        (
            "inversed_deprecated_sections",
            wrap_pyfunction!(inversed_deprecated_sections, m)?,
        ),
        (
            "configuration_description",
            wrap_pyfunction!(configuration_description, m)?,
        ),
        (
            "sensitive_config_values",
            wrap_pyfunction!(sensitive_config_values, m)?,
        ),
        (
            "_provider_metadata_configuration_description",
            wrap_pyfunction!(provider_description, m)?,
        ),
        (
            "_provider_metadata_config_fallback_default_values",
            wrap_pyfunction!(provider_defaults, m)?,
        ),
    ] {
        namespace.set_item(
            name,
            py.import("functools")?
                .getattr("cached_property")?
                .call1((function,))?,
        )?;
    }
    let class = py.import("builtins")?.getattr("type")?.call1((
        "AirflowConfigParser",
        (base,),
        namespace,
    ))?;
    let shared = py.import("airflow._shared.configuration")?;
    if !shared.hasattr("AirflowConfigParser")? {
        shared.add("AirflowConfigParser", &class)?;
    }
    m.add(
        "AirflowConfigException",
        shared.getattr("AirflowConfigException")?,
    )?;
    m.add("AirflowConfigParser", &class)?;
    let conf = class.call0()?;
    m.add("conf", &conf)?;
    if !boolean(py, "unit_test_mode")? {
        conf.call_method1("read", (path,))?;
        if conf
            .call_method1("has_option", ("core", "airflow_home"))?
            .is_truthy()?
            && !py
                .import("os")?
                .getattr("environ")?
                .contains("AIRFLOW_HOME")?
        {
            m.setattr(
                "AIRFLOW_HOME",
                conf.call_method1("get", ("core", "airflow_home"))?,
            )?;
        }
    }
    if boolean(py, "unit_test_mode")? {
        load_test_config(py, &conf)?;
    }
    m.add(
        "secrets_backend_list",
        initialize_secrets_backends(py, None)?,
    )?;
    conf.call_method0("validate")?;
    Ok(())
}

fn config_error(py: Python<'_>, message: String) -> PyResult<PyErr> {
    Ok(PyErr::from_value(
        py.import("airflow.exceptions")?
            .getattr("AirflowConfigException")?
            .call1((message,))?,
    ))
}

fn expand(mut value: Bound<'_, PyAny>) -> PyResult<Bound<'_, PyAny>> {
    if !value.is_instance_of::<pyo3::types::PyString>() {
        return Ok(value);
    }
    let path = value.py().import("os.path")?;
    loop {
        let next =
            path.call_method1("expanduser", (path.call_method1("expandvars", (&value,))?,))?;
        if next.eq(&value)? {
            return Ok(value);
        }
        value = next;
    }
}

fn core<'py>(py: Python<'py>, key: &str, fallback: Option<&str>) -> PyResult<Bound<'py, PyAny>> {
    let conf = py.import(MODULE)?.getattr("conf")?;
    let options = PyDict::new(py);
    if let Some(value) = fallback {
        options.set_item("fallback", value)?;
    }
    conf.call_method("get", ("core", key), Some(&options))
}

#[pyfunction(signature=(parser, section, option, value=None))]
fn set(
    parser: &Bound<'_, PyAny>,
    section: &Bound<'_, PyAny>,
    option: &Bound<'_, PyAny>,
    value: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let section = section.call_method0("lower")?;
    let option = option.call_method0("lower")?;
    let description = parser.getattr("configuration_description")?;
    if !parser
        .call_method1("has_section", (&section,))?
        .is_truthy()?
        && description.is_truthy()?
        && description.contains(&section)?
    {
        parser.call_method1("add_section", (&section,))?;
    }
    parser
        .py()
        .import("configparser")?
        .getattr("ConfigParser")?
        .call_method1("set", (parser, section, option, value))?;
    Ok(())
}

fn remove_default_flag() -> Py<PyAny> {
    Python::attach(|py| PyBool::new(py, true).to_owned().into_any().unbind())
}

#[pyfunction(signature=(parser, section, option, remove_default=remove_default_flag()), text_signature="(self, section, option, remove_default=True)")]
fn remove_option(
    py: Python<'_>,
    parser: &Bound<'_, PyAny>,
    section: &Bound<'_, PyAny>,
    option: &Bound<'_, PyAny>,
    remove_default: Py<PyAny>,
) -> PyResult<()> {
    let section = section.call_method0("lower")?;
    let option = option.call_method0("lower")?;
    // Public lookups also see environment overrides. Check only stored options.
    let base = py.import("configparser")?.getattr("ConfigParser")?;
    let entry = (parser, &section, &option);
    if base.call_method1("has_option", entry)?.is_truthy()? {
        base.call_method1("remove_option", entry)?;
    }
    if remove_default.bind(py).is_truthy()? {
        let defaults = parser.getattr("_default_values")?;
        let entry = (&section, &option);
        if defaults.call_method1("has_option", entry)?.is_truthy()? {
            defaults.call_method1("remove_option", entry)?;
        }
    }
    Ok(())
}

#[pyfunction(signature = (parser, section, key, suppress_warnings=false, lookup_from_deprecated=true, _extra_stacklevel=0, team_name=None, **kwargs))]
#[allow(clippy::too_many_arguments)]
fn get<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    suppress_warnings: bool,
    lookup_from_deprecated: bool,
    _extra_stacklevel: i32,
    team_name: Option<&Bound<'py, PyAny>>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = parser.py();
    let mut section = section.to_lowercase();
    let mut key = key.to_lowercase();
    let mut previous: Option<(String, String)> = None;
    let mut warn =
        !suppress_warnings && !parser.getattr("_suppress_future_warnings")?.is_truthy()?;
    if lookup_from_deprecated {
        let pair = (&section, &key);
        let inverse = parser.getattr("inversed_deprecated_options")?;
        let aliases = parser.getattr("deprecated_options")?;
        let old_sections = parser.getattr("inversed_deprecated_sections")?;
        let sections = parser.getattr("deprecated_sections")?;
        if old_sections.contains(&section)? || inverse.contains(pair)? {
            let (new_section, new_key) = if old_sections.contains(&section)? {
                (
                    old_sections.get_item(&section)?.extract::<String>()?,
                    key.clone(),
                )
            } else {
                inverse.get_item(pair)?.extract()?
            };
            if warn {
                warn_rename(
                    py,
                    &section,
                    &key,
                    &new_section,
                    &new_key,
                    _extra_stacklevel,
                )?;
                warn = false;
            }
            previous = Some((section, key));
            section = new_section;
            key = new_key;
        } else if sections.contains(&section)? {
            previous = Some((
                sections.get_item(&section)?.get_item(0)?.extract()?,
                key.clone(),
            ));
        } else if aliases.contains(pair)? {
            let alias = aliases.get_item(pair)?;
            previous = Some((alias.get_item(0)?.extract()?, alias.get_item(1)?.extract()?));
        }
    }
    let previous = previous.as_ref().map(|(s, k)| (s.as_str(), k.as_str()));
    let options = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    let team = team_name
        .map(|v| v.extract::<String>())
        .transpose()?
        .filter(|s| !s.is_empty());
    let sources = Sources {
        env: true,
        commands: true,
        secrets: true,
    };
    if let Some((value, _, renamed)) = sources.lookup(
        parser,
        (&section, &key),
        previous,
        team.as_deref(),
        &options,
    )? {
        if renamed
            && warn
            && let Some((s, k)) = previous
        {
            warn_rename(py, s, k, &section, &key, _extra_stacklevel)?;
        }
        return Ok(value);
    }
    let missing = parser.getattr("_missing")?;
    // Raw defaults escape interpolated percent signs, unlike raw file reads.
    let raw = options.call_method1("pop", ("raw", false))?.is_truthy()?;
    let fallback = options.call_method1("pop", ("fallback", &missing))?;
    let value = get_default_value(parser, &section, &key, Some(&fallback), raw, Some(&options))?;
    if !value.is(&missing) {
        return expand(value);
    }
    if !suppress_warnings {
        py.import("logging")?
            .call_method1("getLogger", (MODULE,))?
            .call_method1(
                "warning",
                ("section/key [%s/%s] not found in config", &section, &key),
            )?;
    }
    Err(config_error(
        py,
        format!("section/key [{section}/{key}] not found in config"),
    )?)
}

pub(super) fn ignore_syntax(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    core(py, "dag_ignore_file_syntax", Some("glob"))
}

// Dispatch through the live parser's get so all lookup keywords and
// deprecated-option handling stay with the same implementation.
fn typed_value<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let options = kwargs.cloned().unwrap_or_else(|| PyDict::new(parser.py()));
    if options.contains("_extra_stacklevel")? {
        return Err(pyo3::exceptions::PyTypeError::new_err(
            "get() got multiple values for keyword argument '_extra_stacklevel'",
        ));
    }
    options.set_item("_extra_stacklevel", 1)?;
    parser.call_method("get", (section, key), Some(&options))
}

fn boolean(py: Python<'_>, key: &str) -> PyResult<bool> {
    getboolean(&py.import(MODULE)?.getattr("conf")?, "core", key, None)
}

#[pyfunction(signature=(parser, section, key, **kwargs))]
fn getboolean(
    parser: &Bound<'_, PyAny>,
    section: &str,
    key: &str,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<bool> {
    let py = parser.py();
    let value = typed_value(parser, section, key, kwargs)?
        .str()?
        .extract::<String>()?;
    let normalized = value
        .split('#')
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    match normalized.as_str() {
        "t" | "true" | "1" => Ok(true),
        "f" | "false" | "0" => Ok(false),
        _ => Err(config_error(
            py,
            format!(
                r#"Failed to convert value to bool. Please check "{key}" key in "{section}" section. Current value: "{normalized}"."#
            ),
        )?),
    }
}

pub(super) fn load_examples(py: Python<'_>) -> PyResult<bool> {
    boolean(py, "LOAD_EXAMPLES")
}

pub(super) fn multi_team(py: Python<'_>) -> PyResult<bool> {
    boolean(py, "multi_team")
}

pub(super) fn dagbag_import_timeout(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    getfloat(
        &py.import(MODULE)?.getattr("conf")?,
        "core",
        "DAGBAG_IMPORT_TIMEOUT",
        None,
    )
}

fn numeric_value<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
    kind: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let value = typed_value(parser, section, key, kwargs)?;
    if value.is_none() {
        return Err(config_error(
            parser.py(),
            format!(
                r#"Failed to convert value None to {kind}. Please check "{key}" key in "{section}" section is set."#
            ),
        )?);
    }
    Ok(value)
}

#[pyfunction(signature=(parser, section, key, **kwargs))]
fn getfloat<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = parser.py();
    let value = numeric_value(parser, section, key, kwargs, "float")?;
    match py.import("builtins")?.getattr("float")?.call1((&value,)) {
        Err(err) if err.is_instance_of::<PyValueError>(py) => Err(config_error(
            py,
            format!(
                r#"Failed to convert value to float. Please check "{key}" key in "{section}" section. Current value: "{value}"."#
            ),
        )?),
        result => result,
    }
}

pub(super) fn parallelism(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    getint(
        &py.import(MODULE)?.getattr("conf")?,
        "core",
        "PARALLELISM",
        None,
    )
}

#[pyfunction(signature=(parser, section, key, **kwargs))]
fn getint<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = parser.py();
    let value = numeric_value(parser, section, key, kwargs, "int")?;
    let builtins = py.import("builtins")?;
    let integer = builtins.getattr("int")?;
    match integer.call1((&value,)) {
        Err(err) if err.is_instance_of::<PyValueError>(py) => (),
        result => return result,
    }
    // Airflow accepts an integral floating-point representation, including
    // scientific notation. Keep Python's arbitrary precision integer result.
    match builtins.getattr("float")?.call1((&value,)) {
        Ok(number) if number.call_method0("is_integer")?.is_truthy()? => integer.call1((number,)),
        Err(err) if !err.is_instance_of::<PyValueError>(py) => Err(err),
        _ => Err(config_error(
            py,
            format!(
                r#"Failed to convert value to int. Please check "{key}" key in "{section}" section. Current value: "{value}"."#
            ),
        )?),
    }
}

#[pyfunction(signature=(worker_mode=false))]
fn get_custom_secret_backend(py: Python<'_>, worker_mode: bool) -> PyResult<Bound<'_, PyAny>> {
    backend(&py.import(MODULE)?.getattr("conf")?, worker_mode)
}

#[pyfunction(signature=(default_backends=None))]
fn initialize_secrets_backends<'py>(
    py: Python<'py>,
    default_backends: Option<Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let defaults = py
        .import("airflow.secrets")?
        .getattr("DEFAULT_SECRETS_SEARCH_PATH")?;
    let paths = default_backends.as_ref().unwrap_or(&defaults);
    let backends = PyList::empty(py);
    let custom = get_custom_secret_backend(py, paths.ne(&defaults)?)?;
    if !custom.is_none() {
        backends.append(custom)?;
    }
    let import = py
        .import("airflow._shared.module_loading")?
        .getattr("import_string")?;
    for path in paths.try_iter()? {
        backends.append(import.call1((path?,))?.call0()?)?;
    }
    let connection = py.import("airflow.models")?.getattr("Connection")?;
    for backend in backends.iter() {
        backend.call_method1("_set_connection_class", (&connection,))?;
    }
    Ok(backends.into_any())
}

#[pyfunction(signature=(default_backends=None))]
fn ensure_secrets_loaded<'py>(
    py: Python<'py>,
    default_backends: Option<Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let current = py.import(MODULE)?.getattr("secrets_backend_list")?;
    if current.len()? == 2 {
        return initialize_secrets_backends(py, default_backends);
    }
    if let Some(paths) = default_backends
        && paths.ne(py
            .import("airflow.secrets")?
            .getattr("DEFAULT_SECRETS_SEARCH_PATH")?)?
    {
        return initialize_secrets_backends(py, Some(paths));
    }
    Ok(current)
}

#[pyfunction]
fn initialize_auth_manager(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let class = py
        .import(MODULE)?
        .getattr("conf")?
        .call_method1("getimport", ("core", "auth_manager"))?;
    if !class.is_truthy()? {
        return Err(config_error(py,"No auth manager defined in the config. Please specify one using section/key [core/auth_manager].".into())?);
    }
    class.call0()
}

#[pyfunction]
fn mask_secrets(py: Python<'_>, parser: &Bound<'_, PyAny>) -> PyResult<()> {
    let core = py
        .import("airflow._shared.secrets_masker")?
        .getattr("mask_secret")?;
    let sdk = py.import("airflow.sdk.log")?.getattr("mask_secret")?;
    let mask = |value: Bound<'_, PyAny>| -> PyResult<()> {
        core.call1((&value,))?;
        sdk.call1((value,))?;
        Ok(())
    };
    let options = PyDict::new(py);
    options.set_item("suppress_warnings", true)?;
    let error = py
        .import("airflow.exceptions")?
        .getattr("AirflowConfigException")?;
    for pair in parser.getattr("sensitive_config_values")?.try_iter()? {
        let pair = pair?;
        let pair = pair.cast::<PyTuple>()?;
        let result = parser.call_method("get", pair, Some(&options));
        match result {
            Ok(value) => mask(value)?,
            Err(e) if e.matches(py, &error)? => (),
            Err(e) => return Err(e),
        }
    }
    for section in ["secrets", "workers"] {
        for value in backend_overrides(py, section)?.values().iter() {
            mask(value)?;
        }
    }
    Ok(())
}

#[pyfunction]
fn validate(py: Python<'_>, parser: &Bound<'_, PyAny>) -> PyResult<()> {
    let option = ("database", "sql_alchemy_conn");
    let url = parser.call_method1("get", option)?.extract::<String>()?;
    if url.contains("sqlite")
        && py
            .import("sqlite3")?
            .getattr("sqlite_version_info")?
            .lt((3, 15, 0))?
    {
        return Err(config_error(
            py,
            "error: SQLite C library too old (< 3.15.0).".into(),
        )?);
    }
    let levels = &[
        "CRITICAL", "FATAL", "ERROR", "WARN", "WARNING", "INFO", "DEBUG",
    ][..];
    for (section, key, allowed) in [
        (
            "core",
            "default_task_weight_rule",
            &["absolute", "downstream", "upstream"][..],
        ),
        ("core", "dag_ignore_file_syntax", &["regexp", "glob"]),
        (
            "dag_processor",
            "file_parsing_sort_mode",
            &["modified_time", "random_seeded_by_host", "alphabetical"],
        ),
        ("logging", "logging_level", levels),
        ("logging", "fab_logging_level", levels),
        ("logging", "celery_logging_level", levels),
        ("logging", "uvicorn_logging_level", levels),
        ("logging", "gunicorn_logging_level", levels),
        (
            "webserver",
            "analytical_tool",
            &["google_analytics", "metarouter", "segment", "matomo", ""],
        ),
        (
            "api",
            "grid_view_sorting_order",
            &["topological", "hierarchical_alphabetical"],
        ),
        ("logging", "dag_processor_log_target", &["file", "stdout"]),
    ] {
        if parser
            .call_method1("has_option", (section, key))?
            .is_truthy()?
        {
            let value = parser.call_method1("get", (section, key))?;
            if value.is_truthy()? && !allowed.contains(&value.extract::<&str>()?) {
                return Err(config_error(
                    py,
                    format!(
                        "`[{section}] {key}` should not be {}. Possible values: {}.",
                        value.repr()?,
                        allowed.join(", ")
                    ),
                )?);
            }
        }
    }
    for (s, opts) in parser
        .getattr("deprecated_values")?
        .cast::<PyDict>()?
        .iter()
    {
        for (k, pair) in opts.cast::<PyDict>()?.iter() {
            let old = parser.call_method1("get", (&s, &k))?;
            let new = pair
                .get_item(0)?
                .call_method1("sub", (pair.get_item(1)?, &old))?;
            if new.ne(&old)? {
                parser.getattr("upgraded_values")?.set_item((&s, &k), old)?;
                py.import("os")?.getattr("environ")?.set_item(
                    env_name(&s.extract::<String>()?, &k.extract::<String>()?, None),
                    new,
                )?;
            }
        }
    }
    if let Some((scheme, rest)) = url.split_once("://")
        && matches!(scheme, "postgres" | "postgres+psycopg2" | "postgresql")
    {
        let driver = if py
            .import("importlib.util")?
            .call_method1("find_spec", ("psycopg",))?
            .is_none()
        {
            "psycopg2"
        } else {
            "psycopg"
        };
        parser.getattr("upgraded_values")?.set_item(option, &url)?;
        py.import("os")?.getattr("environ")?.set_item(
            "AIRFLOW__DATABASE__SQL_ALCHEMY_CONN",
            format!("postgresql+{driver}://{rest}"),
        )?;
        py.import("os")?
            .getattr("environ")?
            .call_method1("pop", ("AIRFLOW__CORE__SQL_ALCHEMY_CONN", py.None()))?;
    }
    parser.setattr("is_validated", true)
}

fn base_parser(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("configparser")?.getattr("ConfigParser")
}
fn flag(opt: &Bound<'_, PyAny>, name: &str) -> PyResult<bool> {
    opt.call_method1("get", (name,))?.is_truthy()
}

#[pyfunction]
fn provider_description<'py>(parser: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let py = parser.py();
    let result = PyDict::new(py);
    let manager = py
        .import("airflow.providers_manager")?
        .getattr("ProvidersManager")?
        .call0()?;
    for pair in manager.getattr("provider_configs")?.try_iter()? {
        result.call_method1("update", (pair?.get_item(1)?,))?;
    }
    Ok(result)
}

#[pyfunction]
fn provider_defaults<'py>(parser: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    create_default_config_parser(
        parser.py(),
        &parser.getattr("_provider_metadata_configuration_description")?,
    )
}

#[pyfunction]
fn configuration_description<'py>(parser: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = parser.py();
    let core = parser.getattr("_configuration_description")?;
    if !parser
        .getattr("_use_providers_configuration")?
        .is_truthy()?
    {
        return Ok(core);
    }
    let copy = py.import("copy")?.getattr("deepcopy")?;
    let result = copy.call1((core,))?;
    let options = |s: &Bound<'py, PyAny>| {
        result
            .call_method1("setdefault", (s, PyDict::new(py)))?
            .call_method1("setdefault", ("options", PyDict::new(py)))
    };
    for (s, meta) in parser
        .getattr("_provider_metadata_configuration_description")?
        .cast::<PyDict>()?
        .iter()
    {
        if !result.contains(&s)? {
            result.set_item(&s, copy.call1((&meta,))?)?;
            continue;
        }
        let opts = options(&s)?;
        for (key, value) in meta.get_item("options")?.cast::<PyDict>()?.iter() {
            opts.call_method1("setdefault", (key, copy.call1((value,))?))?;
        }
    }
    let cfg = parser.getattr("_provider_cfg_config_fallback_default_values")?;
    for s in cfg.call_method0("sections")?.try_iter()? {
        let s = s?;
        let opts = options(&s)?;
        for item in cfg.call_method1("items", (s,))?.try_iter()? {
            let (k, v) = item?.extract::<(String, String)>()?;
            let opt = opts.call_method1("setdefault", (&k, PyDict::new(py)))?;
            opt.call_method1("setdefault", ("default", v))?;
            if k.ends_with("password") || k.ends_with("secret") {
                opt.call_method1("setdefault", ("sensitive", true))?;
            }
        }
    }
    Ok(result)
}

#[pyfunction]
fn sensitive_config_values(
    parser: &Bound<'_, PyAny>,
) -> PyResult<std::collections::HashSet<(String, String)>> {
    let mut result = std::collections::HashSet::new();
    for (section, meta) in parser
        .getattr("configuration_description")?
        .cast::<PyDict>()?
        .iter()
    {
        for (key, option) in meta.get_item("options")?.cast::<PyDict>()?.iter() {
            if flag(&option, "sensitive")? {
                result.insert((
                    section.extract::<String>()?.to_lowercase(),
                    key.extract::<String>()?.to_lowercase(),
                ));
            }
        }
    }
    let aliases = parser.getattr("deprecated_options")?;
    let sections = parser.getattr("deprecated_sections")?;
    for (s, k) in result.clone() {
        if aliases.contains((&s, &k))? {
            let old = aliases.get_item((&s, &k))?;
            result.insert((old.get_item(0)?.extract()?, old.get_item(1)?.extract()?));
        }
        if sections.contains(&s)? {
            result.insert((sections.get_item(&s)?.get_item(0)?.extract()?, k));
        }
    }
    Ok(result)
}

#[pyfunction]
fn is_sensitive_option(parser: &Bound<'_, PyAny>, section: &str, key: &str) -> PyResult<bool> {
    let sensitive = parser.getattr("sensitive_config_values")?;
    let s = section.to_lowercase();
    let k = key.to_lowercase();
    let name = format!("{s}__{k}");
    let (s, k) = name
        .rsplit_once("___")
        .and_then(|(_, tail)| tail.split_once("__"))
        .unwrap_or((&s, &k));
    let base = s.rsplit('=').next().unwrap_or(s);
    if (base == "secrets" && k.starts_with("backend_kwarg__"))
        || (base == "workers" && k.starts_with("secrets_backend_kwarg__"))
    {
        return Ok(true);
    }
    let plain = k
        .strip_suffix("_cmd")
        .or_else(|| k.strip_suffix("_secret"))
        .unwrap_or(k);
    Ok(sensitive.contains((base, k))? || sensitive.contains((base, plain))?)
}

#[pyfunction]
fn is_template(parser: &Bound<'_, PyAny>, section: &str, key: &str) -> PyResult<bool> {
    let desc = parser.getattr("configuration_description")?;
    if !desc.contains(section)? {
        return Ok(false);
    }
    let opts = desc.get_item(section)?.get_item("options")?;
    Ok(opts.contains(key)? && flag(&opts.get_item(key)?, "is_template")?)
}
fn env_name(s: &str, k: &str, team: Option<&str>) -> String {
    let prefix = team.map(|t| format!("{t}___")).unwrap_or_default();
    format!("AIRFLOW__{prefix}{}__{k}", s.replace('.', "_")).to_uppercase()
}
fn backend_overrides<'py>(py: Python<'py>, section: &str) -> PyResult<Bound<'py, PyDict>> {
    let key = if section == "workers" {
        "secrets_backend_kwarg"
    } else {
        "backend_kwarg"
    };
    let prefix = env_name(section, key, None) + "__";
    let vars = py.import("os")?.getattr("environ")?;
    let result = PyDict::new(py);
    for name in vars.try_iter()? {
        let name = name?.extract::<String>()?;
        if let Some(k) = name.strip_prefix(&prefix).filter(|k| !k.is_empty()) {
            result.set_item(k.to_lowercase(), vars.get_item(&name)?)?;
        }
    }
    Ok(result)
}
fn backend<'py>(parser: &Bound<'py, PyAny>, worker: bool) -> PyResult<Bound<'py, PyAny>> {
    let py = parser.py();
    let (s, k) = if worker {
        ("workers", "secrets_backend")
    } else {
        ("secrets", "backend")
    };
    let class = parser.call_method1("getimport", (s, k))?;
    if class.is_none() {
        return if worker {
            backend(parser, false)
        } else {
            Ok(class)
        };
    }
    let kwargs = match parser.call_method1("getjson", (s, format!("{k}_kwargs"))) {
        Ok(v) => v.cast_into::<PyDict>().unwrap_or_else(|_| PyDict::new(py)),
        Err(e)
            if e.matches(
                py,
                &py.import("airflow.exceptions")?
                    .getattr("AirflowConfigException")?,
            )? =>
        {
            PyDict::new(py)
        }
        Err(e) => return Err(e),
    };
    kwargs.call_method1("update", (backend_overrides(py, s)?,))?;
    class.call((), Some(&kwargs))
}

fn warn_rename(
    py: Python<'_>,
    s: &str,
    k: &str,
    new_s: &str,
    new_k: &str,
    extra: i32,
) -> PyResult<()> {
    py.import("warnings")?.call_method1(
        "warn",
        (
            format!("section/key [{s}/{k}] has been deprecated, use [{new_s}/{new_k}] instead"),
            py.import("builtins")?.getattr("FutureWarning")?,
            2 + extra,
        ),
    )?;
    Ok(())
}

// Both live reads and exports stop at the first configured source. An
// overridden command or secret must not be evaluated for its side effects.
struct Sources {
    env: bool,
    commands: bool,
    secrets: bool,
}
impl Sources {
    fn lookup<'py>(
        &self,
        parser: &Bound<'py, PyAny>,
        current: (&str, &str),
        previous: Option<(&str, &str)>,
        team: Option<&str>,
        options: &Bound<'py, PyDict>,
    ) -> PyResult<Option<(Bound<'py, PyAny>, &'static str, bool)>> {
        for (source, enabled) in [
            (
                Source::Env {
                    commands: self.commands,
                    secrets: self.secrets,
                },
                self.env,
            ),
            (Source::File, true),
            (Source::Command, self.commands),
            (Source::Secret, self.secrets),
        ] {
            if !enabled {
                continue;
            }
            for (s, k) in std::iter::once(current).chain(previous) {
                if let Some((value, label)) = source.lookup(parser, s, k, team, options)? {
                    return Ok(Some((value, label, previous == Some((s, k)))));
                }
            }
        }
        Ok(None)
    }
}

#[derive(Clone, Copy)]
enum Source {
    Env { commands: bool, secrets: bool },
    File,
    Command,
    Secret,
}
impl Source {
    fn lookup<'py>(
        self,
        parser: &Bound<'py, PyAny>,
        s: &str,
        k: &str,
        team: Option<&str>,
        options: &Bound<'py, PyDict>,
    ) -> PyResult<Option<(Bound<'py, PyAny>, &'static str)>> {
        let py = parser.py();
        let env = py.import("os")?.getattr("environ")?;
        let base = base_parser(py)?;
        let name = env_name(s, k, team);
        let file = |section: &str,
                    key: &str,
                    kwargs: Option<&Bound<'py, PyDict>>|
         -> PyResult<Option<Bound<'py, PyAny>>> {
            if !base
                .call_method1("has_option", (parser, section, key))?
                .is_truthy()?
            {
                return Ok(None);
            }
            Ok(Some(base.call_method(
                "get",
                (parser, section, key),
                kwargs,
            )?))
        };
        match self {
            Self::Env { .. } if env.contains(&name)? => {
                return Ok(Some((expand(env.get_item(&name)?)?, "env var")));
            }
            Self::Command | Self::Secret if team.is_some() => return Ok(None),
            Self::File => {
                let section = team.map(|t| format!("{t}={s}"));
                return file(section.as_deref().unwrap_or(s), k, Some(options))?
                    .map(|v| Ok((expand(v)?, "airflow.cfg")))
                    .transpose();
            }
            _ => (),
        }
        for suffix in ["cmd", "secret"] {
            let value = match self {
                Self::Env { commands, secrets } => {
                    if (suffix == "cmd" && !commands) || (suffix == "secret" && !secrets) {
                        continue;
                    }
                    env.call_method1("get", (format!("{name}_{}", suffix.to_uppercase()),))?
                }
                Self::Command if suffix == "cmd" => match file(s, &format!("{k}_cmd"), None)? {
                    Some(v) => v,
                    None => continue,
                },
                Self::Secret if suffix == "secret" => {
                    match file(s, &format!("{k}_secret"), None)? {
                        Some(v) => v,
                        None => continue,
                    }
                }
                _ => continue,
            };
            if value.is_none()
                || !parser
                    .getattr("sensitive_config_values")?
                    .contains((s, k))?
            {
                continue;
            }
            if suffix == "cmd" {
                let args = py.import("shlex")?.call_method1("split", (value,))?;
                let output = py
                    .import("subprocess")?
                    .call_method1("check_output", (args,))
                    .map_err(|e| {
                        config_error(py, format!("Cannot execute command for [{s}] {k}"))
                            .unwrap_or(e)
                    })?;
                return Ok(Some((
                    output.call_method1("decode", ("utf-8", "ignore"))?,
                    "cmd",
                )));
            }
            let client = backend(parser, false)?;
            if !client.is_none() {
                let secret = client.call_method1("get_config", (value,)).map_err(|e| {
                    config_error(
                        py,
                        "Cannot retrieve config from alternative secrets backend".into(),
                    )
                    .unwrap_or(e)
                })?;
                if !secret.is_none() {
                    return Ok(Some((secret, "secret")));
                }
            }
        }
        Ok(None)
    }
}

#[pyfunction(signature=(parser,section,key,fallback=None,raw=false,**kwargs))]
fn get_default_value<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    fallback: Option<&Bound<'py, PyAny>>,
    raw: bool,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = parser.py();
    let options = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    options.set_item("fallback", py.None())?;
    let mut value = fallback
        .cloned()
        .unwrap_or_else(|| py.None().into_bound(py));
    for (name, _) in layers(parser)? {
        let v = parser
            .getattr(name)?
            .call_method("get", (section, key), Some(&options))?;
        if !v.is_none() {
            value = v;
            break;
        }
    }
    if raw && value.is_instance_of::<pyo3::types::PyString>() {
        return value.call_method1("replace", ("%", "%%"));
    }
    Ok(value)
}
fn layers(parser: &Bound<'_, PyAny>) -> PyResult<&'static [(&'static str, &'static str)]> {
    const LAYERS: &[(&str, &str)] = &[
        ("_default_values", "default"),
        (
            "_provider_metadata_config_fallback_default_values",
            "provider-metadata-fallback-defaults",
        ),
        (
            "_provider_cfg_config_fallback_default_values",
            "provider-cfg-fallback-defaults",
        ),
    ];
    Ok(
        if parser
            .getattr("_use_providers_configuration")?
            .is_truthy()?
        {
            LAYERS
        } else {
            &LAYERS[..1]
        },
    )
}

#[pyfunction(signature=(parser,section,option,lookup_from_deprecated=true,**kwargs))]
fn has_option(
    parser: &Bound<'_, PyAny>,
    section: &str,
    option: &str,
    lookup_from_deprecated: bool,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<bool> {
    let py = parser.py();
    let opts = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    opts.set_item("fallback", py.None())?;
    opts.set_item("lookup_from_deprecated", lookup_from_deprecated)?;
    opts.set_item("suppress_warnings", true)?;
    match parser.call_method("get", (section, option), Some(&opts)) {
        Ok(v) => Ok(!v.is_none()),
        Err(e)
            if e.matches(
                py,
                &py.import("airflow.exceptions")?
                    .getattr("AirflowConfigException")?,
            )? =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

#[pyfunction(signature=(parser,section,key,**kwargs))]
fn getimport<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = parser.py();
    let value = typed_value(parser, section, key, kwargs)?;
    if !value.is_truthy()? {
        return Ok(py.None().into_bound(py));
    }
    py.import("airflow._shared.module_loading")?
        .call_method1("import_string", (&value,))
        .map_err(|e| {
            config_error(
                py,
                format!("The object could not be loaded. Check [{section}] {key}: {value}"),
            )
            .unwrap_or(e)
        })
}

#[pyfunction(signature=(parser,section,key,fallback=None,**kwargs))]
fn getjson<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    fallback: Option<&Bound<'py, PyAny>>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = parser.py();
    let opts = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    opts.set_item("fallback", py.None())?;
    let value = typed_value(parser, section, key, Some(&opts))?;
    if value.is_none() || value.eq("")? {
        return Ok(fallback
            .cloned()
            .unwrap_or_else(|| py.None().into_bound(py)));
    }
    py.import("json")?
        .call_method1("loads", (value,))
        .map_err(|e| {
            config_error(
                py,
                format!("Unable to parse [{section}] '{key}' as valid json"),
            )
            .unwrap_or(e)
        })
}

#[pyfunction(signature=(parser,section,key,delimiter=",",**kwargs))]
fn getlist<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    delimiter: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let value = typed_value(parser, section, key, kwargs)?;
    if value.is_none() || value.is_instance_of::<PyList>() {
        return Ok(value);
    }
    let text = value.extract::<String>()?;
    let list = PyList::empty(parser.py());
    if !text.is_empty() {
        for item in text.split(delimiter) {
            list.append(item.trim())?;
        }
    }
    Ok(list.into_any())
}

#[pyfunction(signature=(parser,section,key,**kwargs))]
fn get_mandatory_value<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    mandatory(typed_value(parser, section, key, kwargs)?, section, key)
}

#[pyfunction(signature=(parser,section,key,**kwargs))]
fn get_mandatory_list_value<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    mandatory(
        parser.call_method("getlist", (section, key), kwargs)?,
        section,
        key,
    )
}
fn mandatory<'py>(v: Bound<'py, PyAny>, section: &str, key: &str) -> PyResult<Bound<'py, PyAny>> {
    if v.is_none() {
        return Err(PyValueError::new_err(format!(
            "The value {section}/{key} should be set!"
        )));
    }
    Ok(v)
}

#[pyfunction(signature=(parser,section,key,enum_class,**kwargs))]
fn getenum<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    enum_class: &Bound<'py, PyAny>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let val = typed_value(parser, section, key, kwargs)?;
    if let Ok(v) = enum_class.get_item(&val) {
        return Ok(v);
    }
    if let Some(kwargs) = kwargs
        && let Some(fallback) = kwargs.get_item("fallback")?
        && let Ok(v) = enum_class.get_item(fallback)
    {
        return Ok(v);
    }
    Err(config_error(
        parser.py(),
        format!("Failed to convert [{section}] {key} to enum"),
    )?)
}

#[pyfunction(signature=(parser,section,key,enum_class,delimiter=",",**kwargs))]
fn getenumlist<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    enum_class: &Bound<'py, PyAny>,
    delimiter: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyList>> {
    let py = parser.py();
    let opts = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    opts.call_method1("setdefault", ("fallback", PyList::empty(py)))?;
    let list = PyList::empty(py);
    for v in getlist(parser, section, key, delimiter, Some(&opts))?.try_iter()? {
        if let Ok(item) = enum_class.get_item(v?) {
            list.append(item)?;
        }
    }
    Ok(list)
}

#[pyfunction(signature=(parser,section,key,fallback=None,**kwargs))]
fn gettimedelta<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    fallback: Option<&Bound<'py, PyAny>>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = parser.py();
    let opts = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    opts.set_item("fallback", fallback)?;
    let v = typed_value(parser, section, key, Some(&opts))?;
    if !v.is_truthy()? {
        return Ok(fallback
            .cloned()
            .unwrap_or_else(|| py.None().into_bound(py)));
    }
    py.import("builtins")?
        .call_method1("int", (v,))
        .and_then(|secs| py.import("datetime")?.call_method1("timedelta", (0, secs)))
        .map_err(|e| config_error(py, format!("Invalid duration [{section}] {key}")).unwrap_or(e))
}

fn set_providers(parser: &Bound<'_, PyAny>, enabled: bool) -> PyResult<()> {
    parser.setattr("_use_providers_configuration", enabled)?;
    for key in ["configuration_description", "sensitive_config_values"] {
        parser
            .getattr("__dict__")?
            .call_method1("pop", (key, parser.py().None()))?;
    }
    Ok(())
}

#[pyfunction]
fn invalidate_cache(parser: &Bound<'_, PyAny>) -> PyResult<()> {
    for key in [
        "inversed_deprecated_options",
        "inversed_deprecated_sections",
        "_provider_metadata_configuration_description",
        "_provider_metadata_config_fallback_default_values",
    ] {
        parser
            .getattr("__dict__")?
            .call_method1("pop", (key, parser.py().None()))?;
    }
    set_providers(
        parser,
        parser
            .getattr("_use_providers_configuration")?
            .is_truthy()?,
    )
}

#[pyfunction]
fn restore_core_default_configuration(parser: &Bound<'_, PyAny>) -> PyResult<()> {
    set_providers(parser, false)
}

#[pyfunction]
fn load_providers_configuration(parser: &Bound<'_, PyAny>) -> PyResult<()> {
    set_providers(parser, true)
}

#[pyclass(module = "airflow.configuration")]
struct ConfigScope {
    parser: Py<PyAny>,
    providers: Option<bool>,
    previous: bool,
}
#[pymethods]
impl ConfigScope {
    fn __enter__(&mut self, py: Python<'_>) -> PyResult<()> {
        let parser = self.parser.bind(py);
        if let Some(enabled) = self.providers {
            self.previous = parser
                .getattr("_use_providers_configuration")?
                .is_truthy()?;
            set_providers(parser, enabled)
        } else {
            self.previous = parser.getattr("_suppress_future_warnings")?.is_truthy()?;
            parser.setattr("_suppress_future_warnings", true)
        }
    }
    fn __exit__(
        &self,
        py: Python<'_>,
        _ty: &Bound<'_, PyAny>,
        _value: &Bound<'_, PyAny>,
        _trace: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let parser = self.parser.bind(py);
        if self.providers.is_some() {
            set_providers(parser, self.previous)
        } else {
            parser.setattr("_suppress_future_warnings", self.previous)
        }
    }
}

#[pyfunction]
fn make_sure_configuration_loaded(parser: Py<PyAny>, with_providers: bool) -> ConfigScope {
    ConfigScope {
        parser,
        providers: Some(with_providers),
        previous: false,
    }
}

#[pyfunction]
fn suppress_future_warnings(parser: Py<PyAny>) -> ConfigScope {
    ConfigScope {
        parser,
        providers: None,
        previous: false,
    }
}

#[pyfunction]
fn get_sections_including_defaults(parser: &Bound<'_, PyAny>) -> PyResult<Vec<String>> {
    let mut names = parser
        .getattr("configuration_description")?
        .call_method0("keys")?
        .try_iter()?
        .map(|v| v?.extract::<String>())
        .collect::<PyResult<Vec<_>>>()?;
    for s in parser.call_method0("sections")?.extract::<Vec<String>>()? {
        if !names.contains(&s) {
            names.push(s)
        }
    }
    Ok(names)
}

#[pyfunction]
fn get_options_including_defaults(
    parser: &Bound<'_, PyAny>,
    section: &str,
) -> PyResult<Vec<String>> {
    let desc = parser.getattr("configuration_description")?;
    let mut keys = Vec::new();
    if desc.contains(section)? {
        for k in desc.get_item(section)?.get_item("options")?.try_iter()? {
            keys.push(k?.extract::<String>()?);
        }
    }
    if parser
        .call_method1("has_section", (section,))?
        .is_truthy()?
    {
        for k in parser
            .call_method1("options", (section,))?
            .extract::<Vec<String>>()?
        {
            if !keys.contains(&k) {
                keys.push(k)
            }
        }
    }
    Ok(keys)
}

#[pyfunction(signature=(parser,section,team_name=None))]
fn getsection<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    team_name: Option<&str>,
) -> PyResult<Option<Bound<'py, PyDict>>> {
    let py = parser.py();
    let name = team_name
        .map(|t| format!("{t}={section}"))
        .unwrap_or_else(|| section.to_string());
    let mut keys = Vec::new();
    let mut found = false;
    for source in layers(parser)?
        .iter()
        .map(|(attr, _)| parser.getattr(*attr))
        .chain(std::iter::once(Ok(parser.clone())))
    {
        let source = source?;
        if source.call_method1("has_section", (&name,))?.is_truthy()? {
            found = true;
            keys.extend(
                source
                    .call_method1("options", (&name,))?
                    .extract::<Vec<String>>()?,
            );
        }
    }
    let prefix = env_name(section, "", team_name);
    let env = py.import("os")?.getattr("environ")?;
    for var in env.try_iter()? {
        if let Some(key) = var?.extract::<String>()?.strip_prefix(&prefix) {
            let key = key.to_lowercase();
            keys.push(key);
        }
    }
    if !found && keys.is_empty() {
        return Ok(None);
    }
    let opts = PyDict::new(py);
    opts.set_item("team_name", team_name)?;
    let result = PyDict::new(py);
    let types = py.import("builtins")?;
    for key in keys {
        let key = if let Some(plain) = key
            .strip_suffix("_cmd")
            .or_else(|| key.strip_suffix("_secret"))
            && parser
                .getattr("sensitive_config_values")?
                .contains((section, plain))?
            && (team_name.is_none() || env.contains(env_name(section, &key, team_name))?)
        {
            plain.to_owned()
        } else {
            key
        };
        if result.contains(&key)? {
            continue;
        }
        let v = parser.call_method("get", (section, &key), Some(&opts))?;
        if let Ok(n) = types
            .call_method1("int", (&v,))
            .or_else(|_| types.call_method1("float", (&v,)))
        {
            result.set_item(key, n)?;
        } else {
            match v.extract::<String>()?.to_lowercase().as_str() {
                "t" | "true" => result.set_item(key, true)?,
                "f" | "false" => result.set_item(key, false)?,
                _ => result.set_item(key, v)?,
            }
        }
    }
    Ok(Some(result))
}

#[pyfunction(signature=(parser,display_source=false,display_sensitive=false,raw=false,include_env=true,include_cmds=true,include_secret=true))]
fn as_dict<'py>(
    parser: &Bound<'py, PyAny>,
    display_source: bool,
    display_sensitive: bool,
    raw: bool,
    include_env: bool,
    include_cmds: bool,
    include_secret: bool,
) -> PyResult<Bound<'py, PyDict>> {
    if !display_sensitive && !(include_env && include_cmds && include_secret) {
        return Err(PyValueError::new_err(
            "If display_sensitive is false, then include_env, include_cmds, include_secret must all be set as True",
        ));
    }
    let py = parser.py();
    let result = PyDict::new(py);
    let store = |s: &str, k: &str, mut v: Bound<'py, PyAny>, source: &str| -> PyResult<()> {
        let opts = result.call_method1("setdefault", (s, PyDict::new(py)))?;
        if !display_sensitive && is_sensitive_option(parser, s, k)? && v.is_truthy()? {
            v = "< hidden >".into_pyobject(py)?.into_any();
        } else if raw && v.is_instance_of::<pyo3::types::PyString>() {
            v = v.call_method1("replace", ("%", "%%"))?;
        }
        if display_source {
            opts.set_item(k, (v, source))
        } else {
            opts.set_item(k, v)
        }
    };
    for layer in layers(parser)?
        .iter()
        .rev()
        .map(|(attr, label)| parser.getattr(*attr).map(|v| (v, *label)))
        .chain(std::iter::once(Ok((parser.clone(), "airflow.cfg"))))
    {
        let (cfg, label) = layer?;
        for s in cfg.call_method0("sections")?.extract::<Vec<String>>()? {
            for item in cfg.call_method1("items", (&s,))?.try_iter()? {
                let (k, v) = item?.extract::<(String, Bound<'_, PyAny>)>()?;
                store(&s, &k, v, label)?;
            }
        }
    }
    let env = py.import("os")?.getattr("environ")?;
    if include_env {
        for var in env.try_iter()? {
            let var = var?.extract::<String>()?;
            let Some(name) = var.strip_prefix("AIRFLOW__") else {
                continue;
            };
            // Teams use a triple separator. Split it before the section/key
            // pair so a team override replaces its matching INI entry.
            let (team, option) = match name.rsplit_once("___") {
                Some((team, tail)) if !team.is_empty() && tail.contains("__") => (Some(team), tail),
                _ => (None, name),
            };
            if let Some((section, key)) = option.split_once("__") {
                let section = match team {
                    Some(team) => format!("{team}={section}"),
                    None => section.to_owned(),
                };
                store(
                    &section.to_lowercase(),
                    &key.to_lowercase(),
                    expand(env.get_item(&var)?)?,
                    "env var",
                )?;
            }
        }
    }
    let sources = Sources {
        env: include_env,
        commands: include_cmds,
        secrets: include_secret,
    };
    let options = PyDict::new(py);
    let sensitive = parser.getattr("sensitive_config_values")?;
    for (name, opts) in result.iter() {
        let name = name.extract::<String>()?;
        let (team, section) = match name.rsplit_once('=') {
            Some((team, section)) => (Some(team), section),
            None => (None, name.as_str()),
        };
        let mut resolve = std::collections::BTreeSet::new();
        for key in opts.cast::<PyDict>()?.keys().iter() {
            let key = key.extract::<String>()?;
            let option = match key.rsplit_once('_') {
                Some((option, "cmd")) if include_cmds => option,
                Some((option, "secret")) if include_secret => option,
                _ => continue,
            };
            // Only team environment variables support indirect lookups.
            if sensitive.contains((section, option))?
                && (team.is_none()
                    || (include_env && env.contains(env_name(section, &key, team))?))
            {
                resolve.insert(option.to_owned());
                opts.del_item(key)?;
            }
        }
        for option in resolve {
            if let Some((value, label, _)) =
                sources.lookup(parser, (section, &option), None, team, &options)?
            {
                store(&name, &option, value, label)?;
            }
        }
    }
    Ok(result)
}

#[pyfunction(signature=(parser,file,section=None,include_examples=true,include_descriptions=true,include_sources=true,include_env_vars=true,include_providers=true,comment_out_everything=false,hide_sensitive=false,extra_spacing=true,only_defaults=false,show_values=false,**_kwargs))]
#[allow(clippy::too_many_arguments)]
fn write(
    parser: &Bound<'_, PyAny>,
    file: &Bound<'_, PyAny>,
    section: Option<&str>,
    include_examples: bool,
    include_descriptions: bool,
    include_sources: bool,
    include_env_vars: bool,
    include_providers: bool,
    comment_out_everything: bool,
    hide_sensitive: bool,
    extra_spacing: bool,
    only_defaults: bool,
    show_values: bool,
    _kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let py = parser.py();
    let previous = parser
        .getattr("_use_providers_configuration")?
        .is_truthy()?;
    set_providers(parser, include_providers)?;
    let output = (|| -> PyResult<()> {
        let desc = parser.getattr("configuration_description")?;
        let sources = if include_sources {
            Some(as_dict(parser, true, false, true, true, true, true)?)
        } else {
            None
        };
        let emit = |line: String| file.call_method1("write", (line,)).map(|_| ());
        let comment = |meta: &Bound<'_, PyAny>, name: &str| -> PyResult<()> {
            if flag(meta, name)? {
                for line in meta.get_item(name)?.str()?.to_string().lines() {
                    emit(format!("# {line}\n"))?;
                }
            }
            Ok(())
        };
        for s in get_sections_including_defaults(parser)? {
            if section.is_some_and(|section| section != s) {
                continue;
            }
            let meta = desc.call_method1("get", (&s, PyDict::new(py)))?;
            if include_descriptions {
                comment(&meta, "description")?;
            }
            emit(format!("[{s}]\n"))?;
            let opts = meta.call_method1("get", ("options", PyDict::new(py)))?;
            for key in get_options_including_defaults(parser, &s)? {
                let entry = opts.call_method1("get", (&key, PyDict::new(py)))?;
                if include_descriptions {
                    comment(&entry, "description")?;
                }
                if include_examples {
                    comment(&entry, "example")?;
                }
                if include_env_vars {
                    emit(format!("# Variable: {}\n", env_name(&s, &key, None)))?;
                }
                if let Some(sources) = &sources
                    && let Some(section) = sources.get_item(&s)?
                    && section.contains(&key)?
                {
                    emit(format!(
                        "# Source: {}\n",
                        section.get_item(&key)?.get_item(1)?
                    ))?;
                }
                let value = if !show_values {
                    py.None().into_bound(py)
                } else if hide_sensitive && is_sensitive_option(parser, &s, &key)? {
                    "< hidden >".into_pyobject(py)?.into_any()
                } else if only_defaults {
                    get_default_value(parser, &s, &key, None, true, None)?
                } else {
                    let options = PyDict::new(py);
                    options.set_item("raw", true)?;
                    options.set_item("fallback", py.None())?;
                    parser.call_method("get", (&s, &key), Some(&options))?
                };
                let prefix = if comment_out_everything || value.is_none() {
                    "# "
                } else {
                    ""
                };
                let text = if value.is_none() {
                    String::new()
                } else {
                    value.str()?.to_string().replace(
                        '\n',
                        if comment_out_everything {
                            "\n# "
                        } else {
                            "\n    "
                        },
                    )
                };
                emit(format!("{prefix}{key} = {text}\n"))?;
                if extra_spacing {
                    emit("\n".into())?;
                }
            }
        }
        Ok(())
    })();
    set_providers(parser, previous)?;
    output
}

#[pyfunction]
fn inversed_deprecated_options<'py>(parser: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let inverse = PyDict::new(parser.py());
    for (current, old) in parser
        .getattr("deprecated_options")?
        .cast::<PyDict>()?
        .iter()
    {
        inverse.set_item((old.get_item(0)?, old.get_item(1)?), current)?;
    }
    Ok(inverse)
}

#[pyfunction]
fn inversed_deprecated_sections<'py>(parser: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    let inverse = PyDict::new(parser.py());
    for (current, old) in parser
        .getattr("deprecated_sections")?
        .cast::<PyDict>()?
        .iter()
    {
        inverse.set_item(old.get_item(0)?, current)?;
    }
    Ok(inverse)
}

#[pyfunction]
fn optionxform(optionstr: &str) -> &str {
    optionstr
}

#[pyfunction(signature=(parser,section,key,**kwargs))]
fn get_from_provider_cfg_config_fallback_defaults<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    provider_fallback(
        parser,
        "_provider_cfg_config_fallback_default_values",
        section,
        key,
        kwargs,
    )
}

#[pyfunction(signature=(parser,section,key,**kwargs))]
fn get_from_provider_metadata_config_fallback_defaults<'py>(
    parser: &Bound<'py, PyAny>,
    section: &str,
    key: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    provider_fallback(
        parser,
        "_provider_metadata_config_fallback_default_values",
        section,
        key,
        kwargs,
    )
}

fn provider_fallback<'py>(
    parser: &Bound<'py, PyAny>,
    source: &str,
    section: &str,
    key: &str,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let options = PyDict::new(parser.py());
    options.set_item("fallback", parser.getattr("_missing")?)?;
    if let Some(kwargs) = kwargs {
        for name in ["raw", "vars"] {
            if let Some(value) = kwargs.get_item(name)? {
                options.set_item(name, value)?;
            }
        }
    }
    parser
        .getattr(source)?
        .call_method("get", (section, key), Some(&options))
}
