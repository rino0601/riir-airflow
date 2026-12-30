pub(crate) fn file_mode(kind: Option<&str>, link: bool) -> u32 {
    match (link, kind) {
        (true, _) => 0o120000,
        (_, Some("file")) => 0o100000,
        (_, Some("directory")) => 0o040000,
        _ => 0,
    }
}
