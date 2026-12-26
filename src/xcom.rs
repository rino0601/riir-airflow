pub(crate) const MAX_QUOTED_KEY_LENGTH: usize = 200;
pub(crate) const MIN_READABLE_BYTES: usize = 8;

/// Long quoted names require the SHA-256 digest of the original key.
pub(crate) fn quoted_name(key: &str) -> Option<String> {
    let mut quoted = String::with_capacity(key.len());
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in key.as_bytes() {
        let safe = matches!(
            byte,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~'
        );
        if safe {
            quoted.push(*byte as char);
        } else {
            quoted.push('%');
            quoted.push(HEX[(byte >> 4) as usize] as char);
            quoted.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    if quoted.trim_matches('.').is_empty() {
        quoted = quoted.replace('.', "%2E");
    }
    (quoted.len() <= MAX_QUOTED_KEY_LENGTH).then_some(quoted)
}

pub(crate) enum Instance {
    Write(String),
    Task(String),
}

pub(crate) fn build_path(
    prefix: &str,
    [dag, run, task]: [String; 3],
    instance: Instance,
    mut name: String,
    suffix: &str,
    max_length: i64,
) -> Option<String> {
    let head = prefix.strip_suffix('/').unwrap_or(prefix);
    let instance = match instance {
        Instance::Write(id) => format!("write-{id}"),
        Instance::Task(id) => format!("ti-{id}"),
    };
    name.push_str(suffix);
    let mut parts = vec![head.to_owned(), dag, run, task, instance, name];
    let mut length = parts
        .iter()
        .filter(|part| !part.is_empty())
        .map(|part| part.len() + 1)
        .sum::<usize>()
        - 1;
    let readable = &mut parts[1..=3];
    while length > max_length.max(0) as usize {
        // Break ties in DAG, run, task order. Removing a whole character
        // can take the component below the minimum.
        let (_, longest) = readable
            .iter_mut()
            .enumerate()
            .max_by_key(|(index, part)| (part.len(), std::cmp::Reverse(*index)))?;
        if longest.len() <= MIN_READABLE_BYTES {
            return None;
        }
        length -= longest.pop()?.len_utf8();
    }
    parts.retain(|part| !part.is_empty());
    Some(parts.join("/"))
}
