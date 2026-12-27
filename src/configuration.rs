//! Precedence of explicit Airflow configuration overrides.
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
