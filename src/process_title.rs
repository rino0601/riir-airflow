use std::io;

#[cfg(target_os = "linux")]
use std::{
    fs::OpenOptions,
    io::{Seek, SeekFrom, Write},
};

#[cfg(target_os = "linux")]
const ARG_START_FIELD: usize = 45;

#[cfg(target_os = "linux")]
pub(crate) fn set_title(title: &str) -> io::Result<()> {
    let stat = std::fs::read_to_string("/proc/self/stat")?;
    let (_, fields) = stat
        .rsplit_once(") ")
        .ok_or_else(|| io::Error::other("invalid /proc/self/stat"))?;
    let mut fields = fields
        .split_whitespace()
        .skip(ARG_START_FIELD)
        .map(str::parse::<u64>);
    let arg_start = parse_field(fields.next())?;
    let arg_end = parse_field(fields.next())?;
    let env_start = parse_field(fields.next())?;
    let env_end = parse_field(fields.next())?;
    if arg_end < arg_start || env_start != arg_end || env_end < env_start {
        return Err(io::Error::other("non-contiguous process arguments"));
    }
    let capacity = usize::try_from(env_end - arg_start)
        .map_err(|_| io::Error::other("process argument area too large"))?;
    if capacity == 0 {
        return Ok(());
    }
    let bytes = title.as_bytes();
    let len = bytes.len().min(capacity - 1);
    let mut area = Vec::with_capacity(capacity);
    area.extend_from_slice(&bytes[..len]);
    area.resize(capacity, 0);
    let mut memory = OpenOptions::new().write(true).open("/proc/self/mem")?;
    memory.seek(SeekFrom::Start(arg_start))?;
    memory.write_all(&area)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn set_title(_title: &str) -> io::Result<()> {
    Ok(())
}

#[cfg(target_os = "linux")]
fn parse_field(field: Option<Result<u64, std::num::ParseIntError>>) -> io::Result<u64> {
    field
        .ok_or_else(|| io::Error::other("short /proc/self/stat"))?
        .map_err(|_| io::Error::other("invalid /proc/self/stat field"))
}
