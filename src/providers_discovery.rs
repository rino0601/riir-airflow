// PEP 503 collapses each run of distribution name separators to one hyphen.
pub(crate) fn normalize_distribution_name(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    for ch in name.chars() {
        if matches!(ch, '-' | '_' | '.') {
            if !normalized.ends_with('-') {
                normalized.push('-');
            }
        } else {
            normalized.push(ch.to_ascii_lowercase());
        }
    }
    normalized
}

pub(crate) fn documentation_url<E>(
    entries: impl IntoIterator<Item = Result<String, E>>,
) -> Result<Option<String>, E> {
    for entry in entries {
        let value = entry?;
        if let Some((key, url)) = value.split_once(',')
            && key.trim().eq_ignore_ascii_case("documentation")
        {
            return Ok(Some(url.trim().to_owned()));
        }
    }
    Ok(None)
}

pub(crate) enum PackageNameError {
    Missing,
    Mismatch,
}

// Only the distribution name is normalized. Providers must declare that exact key.
pub(crate) fn validate_package_name(
    distribution: &str,
    declared: Option<&str>,
) -> Result<(), PackageNameError> {
    match declared {
        None | Some("") => Err(PackageNameError::Missing),
        Some(name) if name != distribution => Err(PackageNameError::Mismatch),
        Some(_) => Ok(()),
    }
}

// Airflow 3.4 checks base versions, including pre-releases, and exempts
// source installs identified by PEP 610 local directory metadata.
pub(crate) fn incompatibility_reason<E>(
    name: &str,
    version: impl FnOnce() -> Result<String, E>,
    direct_url: impl FnOnce() -> Result<Option<String>, E>,
    invalid: impl FnOnce(String) -> E,
) -> Result<Option<String>, E> {
    if name != "apache-airflow-providers-common-ai" {
        return Ok(None);
    }
    let version = version()?;
    let parsed = version
        .parse::<pep440_rs::Version>()
        .map_err(|e| invalid(e.to_string()))?;
    if parsed.epoch() > 0 || parsed.release()[0] >= 1 {
        return Ok(None);
    }
    if direct_url()?
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .is_some_and(|value| value.get("dir_info").is_some())
    {
        return Ok(None);
    }
    Ok(Some(format!(
        "Skipping incompatible provider {name} {version}; install {name}>=1.0.0 for this version of Airflow."
    )))
}
