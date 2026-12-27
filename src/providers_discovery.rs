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
