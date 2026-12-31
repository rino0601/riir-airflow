//! Airflow configuration names, value parsing and precedence of overrides and defaults.

use std::collections::HashSet;

pub(crate) const SERVER_BACKENDS: [&str; 2] = [
    "airflow.secrets.environment_variables.EnvironmentVariablesBackend",
    "airflow.secrets.metastore.MetastoreBackend",
];

const ENV_PREFIX: &str = "AIRFLOW__";

pub(crate) fn parse_boolean(text: &str) -> Result<bool, String> {
    let value = text.split_once('#').map_or(text, |(value, _)| value);
    let normalized = value.trim().to_lowercase();
    match normalized.as_str() {
        "t" | "true" | "1" => Ok(true),
        "f" | "false" | "0" => Ok(false),
        _ => Err(normalized),
    }
}

pub(crate) fn parse_list<'a>(text: &'a str, delimiter: &str) -> Vec<&'a str> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split(delimiter).map(str::trim).collect()
}

pub(crate) fn env_name(section: &str, key: &str, team: Option<&str>) -> String {
    let prefix = team.map(|t| format!("{t}___")).unwrap_or_default();
    format!("{ENV_PREFIX}{prefix}{}__{key}", section.replace('.', "_")).to_uppercase()
}

/// Return the INI section (including any team) and option for configuration exports.
pub(crate) fn parse_env_name(var: &str) -> Option<(String, String)> {
    let name = var.strip_prefix(ENV_PREFIX)?;
    // A triple separator can also be a section separator followed by a leading underscore.
    let (team, option) = match name.rsplit_once("___") {
        Some((team, tail)) if !team.is_empty() && tail.contains("__") => (Some(team), tail),
        _ => (None, name),
    };
    let (section, key) = option.split_once("__")?;
    let section = match team {
        Some(team) => format!("{team}={section}"),
        None => section.to_owned(),
    };
    Some((section.to_lowercase(), key.to_lowercase()))
}

#[derive(Clone, Copy)]
pub(crate) enum DefaultLayer {
    Core,
    ProviderMetadata,
    ProviderFile,
}

pub(crate) struct Defaults {
    pub providers: bool,
}

/// Preserve opaque extension values while editing ordered metadata mappings.
pub(crate) trait Metadata: Sized {
    type Error;
    fn deep_copy(&self) -> Result<Self, Self::Error>;
    fn entries(&self) -> Result<Vec<(String, Self)>, Self::Error>;
    fn contains_key(&self, key: &str) -> Result<bool, Self::Error>;
    fn child(&self, key: &str) -> Result<Self, Self::Error>;
    fn ensure_child(&self, key: &str) -> Result<Self, Self::Error>;
    fn insert_child(&self, key: &str, value: Self) -> Result<(), Self::Error>;
    fn set_default(&self, value: String) -> Result<(), Self::Error>;
    fn mark_sensitive(&self) -> Result<(), Self::Error>;
}

pub(crate) type FileDefaults = Vec<(String, Vec<(String, String)>)>;

impl Defaults {
    pub fn description<M: Metadata>(
        &self,
        core: M,
        provider_metadata: impl FnOnce() -> Result<M, M::Error>,
        provider_file: impl FnOnce() -> Result<FileDefaults, M::Error>,
    ) -> Result<M, M::Error> {
        if !self.providers {
            return Ok(core);
        }
        let result = core.deep_copy()?;
        // Keep the first definition of each option intact, in source order.
        for (section, metadata) in provider_metadata()?.entries()? {
            if !result.contains_key(&section)? {
                result.insert_child(&section, metadata.deep_copy()?)?;
                continue;
            }
            let options = result.child(&section)?.ensure_child("options")?;
            for (key, option) in metadata.child("options")?.entries()? {
                if !options.contains_key(&key)? {
                    options.insert_child(&key, option.deep_copy()?)?;
                }
            }
        }
        // File defaults fill absent fields even on existing options.
        for (section, items) in provider_file()? {
            let options = result.ensure_child(&section)?.ensure_child("options")?;
            for (key, value) in items {
                let option = options.ensure_child(&key)?;
                if !option.contains_key("default")? {
                    option.set_default(value)?;
                }
                if (key.ends_with("password") || key.ends_with("secret"))
                    && !option.contains_key("sensitive")?
                {
                    option.mark_sensitive()?;
                }
            }
        }
        Ok(result)
    }

    pub fn priority(&self) -> impl DoubleEndedIterator<Item = DefaultLayer> {
        use DefaultLayer::*;
        std::iter::once(Core).chain(
            self.providers
                .then_some([ProviderMetadata, ProviderFile])
                .into_iter()
                .flatten(),
        )
    }

    // Exports overwrite entries, so store the highest priority value last.
    pub fn overlay_order(&self) -> impl Iterator<Item = DefaultLayer> {
        self.priority().rev()
    }

    pub fn lookup<T, E>(
        &self,
        fallback: T,
        mut read: impl FnMut(DefaultLayer) -> Result<Option<T>, E>,
    ) -> Result<T, E> {
        for layer in self.priority() {
            if let Some(value) = read(layer)? {
                return Ok(value);
            }
        }
        Ok(fallback)
    }

    pub fn section<'a, E>(
        &self,
        section: &'a str,
        team: Option<&'a str>,
        mut options: impl FnMut(Option<DefaultLayer>, &str) -> Result<Option<Vec<String>>, E>,
    ) -> Result<Section<'a>, E> {
        let name = team.map(|t| format!("{t}={section}"));
        let mut keys = Vec::new();
        let mut found = false;
        for layer in self.priority().map(Some).chain([None]) {
            if let Some(items) = options(layer, name.as_deref().unwrap_or(section))? {
                found = true;
                keys.extend(items);
            }
        }
        Ok(Section {
            section,
            team,
            keys,
            found,
        })
    }

    pub fn including_explicit(mut names: Vec<String>, explicit: Vec<String>) -> Vec<String> {
        for name in explicit {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
}

pub(crate) struct Section<'a> {
    section: &'a str,
    team: Option<&'a str>,
    keys: Vec<String>,
    found: bool,
}

impl Section<'_> {
    pub fn with_environment<E>(
        mut self,
        variables: impl Iterator<Item = Result<String, E>>,
    ) -> Result<Option<Self>, E> {
        let prefix = env_name(self.section, "", self.team);
        for var in variables {
            if let Some(key) = var?.strip_prefix(&prefix) {
                self.keys.push(key.to_lowercase());
            }
        }
        Ok((self.found || !self.keys.is_empty()).then_some(self))
    }

    pub fn visit<E>(
        &self,
        sensitive: impl Fn(&str) -> Result<bool, E>,
        in_env: impl Fn(String) -> Result<bool, E>,
        mut read: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        // Resolve aliases just before each read so callbacks see live settings.
        let mut seen = HashSet::new();
        for key in &self.keys {
            let option = Sources::ALL
                .export_option(key, self.team, &sensitive, || {
                    in_env(env_name(self.section, key, self.team))
                })?
                .unwrap_or(key);
            if seen.insert(option) {
                read(option)?;
            }
        }
        Ok(())
    }
}

pub(crate) struct DictOutput {
    display_source: bool,
    display_sensitive: bool,
    raw: bool,
}

pub(crate) enum DictValue {
    Original,
    Mask(&'static str),
    Escape(&'static str, &'static str),
}

impl DictOutput {
    pub fn new(
        sources: &Sources,
        display_source: bool,
        display_sensitive: bool,
        raw: bool,
    ) -> Result<Self, &'static str> {
        if !display_sensitive && !(sources.env && sources.commands && sources.secrets) {
            return Err(
                "If display_sensitive is false, then include_env, include_cmds, include_secret must all be set as True",
            );
        }
        Ok(Self {
            display_source,
            display_sensitive,
            raw,
        })
    }

    pub fn present<'a, E>(
        &self,
        source: &'a str,
        sensitive: impl FnOnce() -> Result<bool, E>,
        truthy: impl FnOnce() -> Result<bool, E>,
        is_string: impl FnOnce() -> bool,
    ) -> Result<(DictValue, Option<&'a str>), E> {
        let value = if !self.display_sensitive && sensitive()? && truthy()? {
            DictValue::Mask("< hidden >")
        } else if self.raw && is_string() {
            DictValue::Escape("%", "%%")
        } else {
            DictValue::Original
        };
        Ok((value, self.display_source.then_some(source)))
    }
}

pub(crate) struct Sources {
    pub env: bool,
    pub commands: bool,
    pub secrets: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum Method {
    Direct,
    Command,
    Secret,
}

#[derive(Clone, Copy)]
pub(crate) enum Source {
    Env(Method),
    File(Method),
}

impl Source {
    fn label(self) -> &'static str {
        match self {
            Self::Env(Method::Direct) => "env var",
            Self::File(Method::Direct) => "airflow.cfg",
            Self::Env(Method::Command) | Self::File(Method::Command) => "cmd",
            Self::Env(Method::Secret) | Self::File(Method::Secret) => "secret",
        }
    }
}

type Key<'a> = (&'a str, &'a str);

impl Sources {
    const ALL: Self = Self {
        env: true,
        commands: true,
        secrets: true,
    };

    pub fn export_option<'a, E>(
        &self,
        key: &'a str,
        team: Option<&str>,
        sensitive: impl FnOnce(&str) -> Result<bool, E>,
        in_env: impl FnOnce() -> Result<bool, E>,
    ) -> Result<Option<&'a str>, E> {
        let option = match key.rsplit_once('_') {
            Some((option, "cmd")) if self.commands => option,
            Some((option, "secret")) if self.secrets => option,
            _ => return Ok(None),
        };
        // Team files support only direct values.
        Ok((sensitive(option)? && (team.is_none() || (self.env && in_env()?))).then_some(option))
    }

    pub fn lookup<T, E>(
        &self,
        current: Key<'_>,
        previous: Option<Key<'_>>,
        team: Option<&str>,
        mut read: impl FnMut(Source, Key<'_>, Option<&str>) -> Result<Option<T>, E>,
    ) -> Result<Option<(T, &'static str, bool)>, E> {
        let keys = std::iter::once(current).chain(previous);
        let methods = std::iter::once(Method::Direct)
            .chain(self.commands.then_some(Method::Command))
            .chain(self.secrets.then_some(Method::Secret));
        // Environment overrides exhaust each key first. Files prefer direct
        // values across both keys before trying commands, then secrets.
        let env = keys
            .clone()
            .flat_map(|key| methods.clone().map(move |m| (Source::Env(m), key)));
        let file = methods
            .clone()
            .filter(|m| team.is_none() || matches!(m, Method::Direct))
            .flat_map(|m| keys.clone().map(move |key| (Source::File(m), key)));
        for (source, key) in self.env.then_some(env).into_iter().flatten().chain(file) {
            if let Some(value) = read(source, key, team)? {
                return Ok(Some((value, source.label(), previous == Some(key))));
            }
        }
        Ok(None)
    }
}

type OwnedKey = (String, String);

#[derive(Default)]
pub(crate) struct SensitiveOptions(HashSet<OwnedKey>);

impl SensitiveOptions {
    pub fn record<E>(
        &mut self,
        sensitive: bool,
        name: impl FnOnce() -> Result<OwnedKey, E>,
    ) -> Result<(), E> {
        if sensitive {
            let (section, key) = name()?;
            self.0.insert((section.to_lowercase(), key.to_lowercase()));
        }
        Ok(())
    }

    /// Expand only names declared in metadata. Aliases do not chain.
    pub fn with_aliases<E>(
        self,
        previous_option: impl Fn(Key<'_>) -> Result<Option<OwnedKey>, E>,
        previous_section: impl Fn(&str) -> Result<Option<String>, E>,
    ) -> Result<HashSet<OwnedKey>, E> {
        let mut result = HashSet::new();
        for (section, key) in self.0 {
            if let Some(old) = previous_option((&section, &key))? {
                result.insert(old);
            }
            if let Some(old) = previous_section(&section)? {
                result.insert((old, key.clone()));
            }
            result.insert((section, key));
        }
        Ok(result)
    }
}

pub(crate) fn is_sensitive_option<E>(
    section: &str,
    key: &str,
    contains: impl Fn(Key<'_>) -> Result<bool, E>,
) -> Result<bool, E> {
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
    Ok(contains((base, k))? || contains((base, plain))?)
}

pub(crate) trait Aliases<E> {
    fn has_old_section(&self, section: &str) -> Result<bool, E>;
    fn has_old_option(&self, key: Key<'_>) -> Result<bool, E>;
    fn current_section(&self, section: &str) -> Result<String, E>;
    fn current_option(&self, key: Key<'_>) -> Result<OwnedKey, E>;
    fn previous_section(&self, section: &str) -> Result<Option<String>, E>;
    fn previous_option(&self, key: Key<'_>) -> Result<Option<OwnedKey>, E>;
}

pub(crate) struct Names {
    pub current: OwnedKey,
    previous: Option<OwnedKey>,
    warn_on_selection: bool,
}

impl Names {
    pub fn resolve<E>(
        section: &str,
        key: &str,
        aliases: Option<impl Aliases<E>>,
        warn: bool,
        notify: impl FnOnce(&OwnedKey, &OwnedKey) -> Result<(), E>,
    ) -> Result<Self, E> {
        let requested = (section.to_lowercase(), key.to_lowercase());
        let (section, key) = &requested;
        let pair = (section.as_str(), key.as_str());
        let previous = if let Some(aliases) = aliases {
            // Keep membership checks sequential: the mappings can be live.
            if aliases.has_old_section(section)? || aliases.has_old_option(pair)? {
                let current = if aliases.has_old_section(section)? {
                    (aliases.current_section(section)?, key.clone())
                } else {
                    aliases.current_option(pair)?
                };
                if warn {
                    notify(&requested, &current)?;
                }
                return Ok(Self {
                    current,
                    previous: Some(requested),
                    warn_on_selection: false,
                });
            }
            if let Some(old) = aliases.previous_section(section)? {
                Some((old, key.clone()))
            } else {
                aliases.previous_option(pair)?
            }
        } else {
            None
        };
        Ok(Self {
            current: requested,
            previous,
            warn_on_selection: warn,
        })
    }

    pub fn lookup<T, E>(
        &self,
        team: Option<&str>,
        read: impl FnMut(Source, Key<'_>, Option<&str>) -> Result<Option<T>, E>,
        notify: impl FnOnce(&OwnedKey, &OwnedKey) -> Result<(), E>,
    ) -> Result<Option<T>, E> {
        let result = Sources::ALL.lookup(
            (&self.current.0, &self.current.1),
            self.previous
                .as_ref()
                .map(|(s, k)| (s.as_str(), k.as_str())),
            team,
            read,
        )?;
        if self.warn_on_selection
            && matches!(result, Some((_, _, true)))
            && let Some(previous) = &self.previous
        {
            notify(previous, &self.current)?;
        }
        Ok(result.map(|(value, _, _)| value))
    }
}

pub(crate) struct ValidationRule {
    pub section: &'static str,
    pub key: &'static str,
    allowed: &'static [&'static str],
}

impl ValidationRule {
    pub fn accepts(&self, value: &str) -> bool {
        self.allowed.contains(&value)
    }

    pub fn error(&self, repr: impl std::fmt::Display) -> String {
        format!(
            "`[{}] {}` should not be {repr}. Possible values: {}.",
            self.section,
            self.key,
            self.allowed.join(", ")
        )
    }
}

pub(crate) fn validation_rules() -> impl Iterator<Item = ValidationRule> {
    let levels = &[
        "CRITICAL", "FATAL", "ERROR", "WARN", "WARNING", "INFO", "DEBUG",
    ][..];
    [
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
    ]
    .into_iter()
    .map(|(section, key, allowed)| ValidationRule {
        section,
        key,
        allowed,
    })
}

pub(crate) fn minimum_sqlite_version(url: &str) -> Option<(u8, u8, u8)> {
    url.contains("sqlite").then_some((3, 15, 0))
}

pub(crate) struct PostgresUpgrade<'a>(&'a str);

impl<'a> PostgresUpgrade<'a> {
    pub fn from_url(url: &'a str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        matches!(scheme, "postgres" | "postgres+psycopg2" | "postgresql").then_some(Self(rest))
    }

    pub fn url(&self, has_psycopg: bool) -> String {
        let driver = if has_psycopg { "psycopg" } else { "psycopg2" };
        format!("postgresql+{driver}://{}", self.0)
    }
}

/// Emit one write at a time. A failed write must stop subsequent lookups.
pub(crate) struct IniOutput<'a, F> {
    pub section: Option<&'a str>,
    pub include_examples: bool,
    pub include_descriptions: bool,
    pub include_sources: bool,
    pub include_env_vars: bool,
    pub comment_out_everything: bool,
    pub hide_sensitive: bool,
    pub extra_spacing: bool,
    pub only_defaults: bool,
    pub show_values: bool,
    pub emit: F,
}

impl<E, F: Fn(String) -> Result<(), E>> IniOutput<'_, F> {
    pub fn includes(&self, section: &str) -> bool {
        self.section.is_none_or(|selected| selected == section)
    }

    fn comment(&self, text: Option<String>) -> Result<(), E> {
        if let Some(text) = text {
            for line in text.lines() {
                (self.emit)(format!("# {line}\n"))?;
            }
        }
        Ok(())
    }

    pub fn header(
        &self,
        section: &str,
        description: impl FnOnce() -> Result<Option<String>, E>,
    ) -> Result<(), E> {
        if self.include_descriptions {
            self.comment(description()?)?;
        }
        (self.emit)(format!("[{section}]\n"))
    }

    pub fn option(
        &self,
        name: (&str, &str),
        metadata: impl Fn(&str) -> Result<Option<String>, E>,
        source: impl FnOnce() -> Result<Option<String>, E>,
        sensitive: impl FnOnce() -> Result<bool, E>,
        default: impl FnOnce() -> Result<Option<String>, E>,
        current: impl FnOnce() -> Result<Option<String>, E>,
    ) -> Result<(), E> {
        if self.include_descriptions {
            self.comment(metadata("description")?)?;
        }
        let (section, key) = name;
        if self.include_examples {
            self.comment(metadata("example")?)?;
        }
        if self.include_env_vars {
            (self.emit)(format!("# Variable: {}\n", env_name(section, key, None)))?;
        }
        if self.include_sources
            && let Some(source) = source()?
        {
            (self.emit)(format!("# Source: {source}\n"))?;
        }
        let value = if !self.show_values {
            None
        } else if self.hide_sensitive && sensitive()? {
            Some("< hidden >".to_owned())
        } else if self.only_defaults {
            default()?
        } else {
            current()?
        };
        let prefix = if self.comment_out_everything || value.is_none() {
            "# "
        } else {
            ""
        };
        let continuation = if self.comment_out_everything {
            "\n# "
        } else {
            "\n    "
        };
        let text = value.unwrap_or_default().replace('\n', continuation);
        (self.emit)(format!("{prefix}{key} = {text}\n"))?;
        if self.extra_spacing {
            (self.emit)("\n".into())?;
        }
        Ok(())
    }
}
