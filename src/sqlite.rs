use percent_encoding::percent_decode_str;
use std::path::PathBuf;

pub(crate) fn file_path(url: &str) -> Option<PathBuf> {
    let (driver, rest) = url.split_once("://")?;
    if driver.split('+').next()? != "sqlite"
        || !driver
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '+'))
    {
        return None;
    }

    // The first slash separates the authority from the database. Keep any
    // further slashes, literal '+' and '#' and decode only after splitting.
    let (location, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (_, database) = location.split_once('/')?;
    let database = percent_decode_str(database).decode_utf8_lossy();
    if database.is_empty() || database == ":memory:" {
        return None;
    }

    // Repeated nonempty options were sequences, not scalar truth values.
    let mut uri = query.split('&').filter_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (!value.is_empty() && percent_decode_str(key).decode_utf8_lossy() == "uri")
            .then(|| percent_decode_str(value).decode_utf8_lossy())
    });
    if let Some(value) = uri.next()
        && uri.next().is_none()
        && matches!(
            value.to_ascii_lowercase().as_str(),
            "true" | "yes" | "on" | "1"
        )
    {
        return None;
    }
    Some(PathBuf::from(database.as_ref()))
}
