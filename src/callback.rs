pub(crate) fn valid_path(path: &str) -> bool {
    path.split('.').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .enumerate()
                .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
    })
}
