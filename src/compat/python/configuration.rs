//! Startup and core reads share one live parser, including runtime mutations.
//! Rust orders sources. The shared parser handles special options and provider defaults.
use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    types::{PyBool, PyDict, PyList, PyTuple},
};

const MODULE: &str = "airflow.configuration";
const SHARED: &str = "airflow._shared.configuration.parser";

pub(super) fn register(modules: &Bound<'_, PyDict>, loaded: &Bound<'_, PyAny>) -> PyResult<()> {
    // An embedding application may already hold references to a live conf.
    if loaded.contains(MODULE)? {
        return Ok(());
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

fn template<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import("pathlib")?
        .getattr("Path")?
        .call1((py.import("airflow")?.getattr("__file__")?,))?
        .getattr("parent")?
        .call_method1("joinpath", ("config_templates", name))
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
    py.import(SHARED)?.call_method1(
        "configure_parser_from_configuration_description",
        (&defaults, configuration_description, variables(py)?),
    )?;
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
    let yaml = template(py, "config.yml")?.call_method0("read_text")?;
    let description = py
        .import("airflow.utils.yaml")?
        .call_method1("safe_load", (yaml,))?;
    let defaults = create_default_config_parser(py, &description)?;
    let init = py
        .import(SHARED)?
        .getattr("AirflowConfigParser")?
        .getattr("__init__")?;
    let params = PyTuple::new(
        py,
        [
            parser.clone(),
            description,
            defaults,
            py.import("airflow.providers_manager")?
                .getattr("ProvidersManager")?,
            py.import(MODULE)?.getattr("create_default_config_parser")?,
            template(py, "provider_config_fallback_defaults.cfg")?
                .str()?
                .into_any(),
        ],
    )?;
    init.call(params.add(args)?.cast_into::<PyTuple>()?, kwargs)?;
    if let Some(config) = default_config {
        parser.call_method1("_update_defaults_from_string", (config,))?;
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
    let contents = template(py, "unit_tests.cfg")?.call_method0("read_text")?;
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
    let home = get_airflow_home(py)?;
    let path = get_airflow_config(py, &home)?;
    m.add("AIRFLOW_HOME", &home)?;
    m.add("AIRFLOW_CONFIG", &path)?;
    m.add("SECRET_KEY", random_key(py, 16)?)?;
    for (name, folder) in [
        ("TEST_DAGS_FOLDER", "dags"),
        ("TEST_PLUGINS_FOLDER", "plugins"),
    ] {
        let tests = template(py, "config.yml")?
            .call_method0("resolve")?
            .getattr("parents")?
            .get_item(2)?
            .call_method1("joinpath", ("tests", folder))?;
        m.add(
            name,
            if tests.call_method0("exists")?.is_truthy()? {
                tests.str()?.into_any()
            } else {
                py.import("os.path")?
                    .call_method1("join", (&home, folder))?
            },
        )?;
    }
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", MODULE)?;
    let method = py.import("functools")?.getattr("partialmethod")?;
    for (name, function) in [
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
    let base = py.import(SHARED)?.getattr("AirflowConfigParser")?;
    let class = py.import("builtins")?.getattr("type")?.call1((
        "AirflowConfigParser",
        (base,),
        namespace,
    ))?;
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
    get(&conf, "core", key, false, true, 0, None, Some(&options))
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
    let (section, key, old_section, old_key, warned): (
        String,
        String,
        Option<String>,
        Option<String>,
        bool,
    ) = parser
        .call_method1(
            "_resolve_deprecated_lookup",
            (section, key, lookup_from_deprecated, _extra_stacklevel),
        )?
        .extract()?;
    let shared = py.import(SHARED)?;
    let missing = shared.getattr("VALUE_NOT_FOUND_SENTINEL")?;
    let options = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
    if let Some(team) = team_name {
        options.set_item("team_name", team)?;
    }
    let lookup = |method: &str| {
        parser.call_method(
            method,
            (
                &old_key,
                &old_section,
                &key,
                &section,
                !warned,
                _extra_stacklevel,
            ),
            Some(&options),
        )
    };

    if team_name.is_some() || old_key.is_some() {
        for method in ["_get_environment_variables", "_get_option_from_config_file"] {
            let value = lookup(method)?;
            if !value.is(&missing) {
                return Ok(value);
            }
        }
    } else {
        let name = format!(
            "AIRFLOW__{}__{}",
            section.replace('.', "_").to_uppercase(),
            key.to_uppercase()
        );
        let env = py.import("os")?.getattr("environ")?;
        let value = env.call_method1("get", (&name,))?;
        if !value.is_none() {
            return expand(value);
        }
        if env.contains(format!("{name}_CMD"))? || env.contains(format!("{name}_SECRET"))? {
            let value = lookup("_get_environment_variables")?;
            if !value.is(&missing) {
                return Ok(value);
            }
        }
        // Read only the live configured layer, without applying fallback yet.
        let base = py.import("configparser")?.getattr("ConfigParser")?;
        if base
            .call_method1("has_option", (parser, &section, &key))?
            .is_truthy()?
        {
            return expand(base.call_method("get", (parser, &section, &key), Some(&options))?);
        }
    }

    for method in ["_get_option_from_commands", "_get_option_from_secrets"] {
        let value = lookup(method)?;
        if !value.is(&missing) {
            return Ok(value);
        }
    }
    if team_name.is_some() {
        options.del_item("team_name")?;
    }
    // Raw defaults escape interpolated percent signs, unlike raw file reads.
    let raw = options.call_method1("pop", ("raw", false))?.is_truthy()?;
    let fallback = options.call_method1("pop", ("fallback", &missing))?;
    options.set_item("fallback", &missing)?;
    let mut value = fallback;
    for source in [
        "_default_values",
        "_provider_metadata_config_fallback_default_values",
        "_provider_cfg_config_fallback_default_values",
    ] {
        if source != "_default_values"
            && !parser
                .getattr("_use_providers_configuration")?
                .is_truthy()?
        {
            break;
        }
        let default =
            parser
                .getattr(source)?
                .call_method("get", (&section, &key), Some(&options))?;
        if !default.is(&missing) {
            value = default;
            break;
        }
    }
    if !value.is(&missing) {
        if raw && value.is_instance_of::<pyo3::types::PyString>() {
            value = value.call_method1("replace", ("%", "%%"))?;
        }
        return expand(value);
    }
    if !suppress_warnings {
        shared.getattr("log")?.call_method1(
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
    py.import(MODULE)?
        .getattr("conf")?
        .call_method1("_get_custom_secret_backend", (worker_mode,))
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
        let warnings = parser.call_method0("suppress_future_warnings")?;
        warnings.call_method0("__enter__")?;
        let result = parser.call_method("get", pair, Some(&options));
        warnings.call_method1("__exit__", (py.None(), py.None(), py.None()))?;
        match result {
            Ok(value) => mask(value)?,
            Err(e) if e.matches(py, &error)? => (),
            Err(e) => return Err(e),
        }
    }
    let shared = py.import(SHARED)?;
    for pair in [
        ("secrets", "backend_kwargs"),
        ("workers", "secrets_backend_kwargs"),
    ] {
        let prefix = shared.call_method1("_build_kwarg_env_prefix", pair)?;
        for value in shared
            .call_method1("_collect_kwarg_env_vars", (prefix,))?
            .call_method0("values")?
            .try_iter()?
        {
            mask(value?)?;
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
    parser.call_method0("_validate_deprecated_values")?;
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
        parser.call_method1(
            "_update_env_var",
            (option.0, option.1, format!("postgresql+{driver}://{rest}")),
        )?;
        py.import("os")?
            .getattr("environ")?
            .call_method1("pop", ("AIRFLOW__CORE__SQL_ALCHEMY_CONN", py.None()))?;
    }
    parser.setattr("is_validated", true)
}
