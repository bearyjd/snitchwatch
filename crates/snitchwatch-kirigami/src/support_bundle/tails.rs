use std::{
    fs::OpenOptions,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

use snitchwatch_bridge::redact::try_redact_text;

use super::{contains_token, BuildError};

const MAX_TAIL_BYTES: u64 = 128 * 1024;
const MAX_LINE_BYTES: usize = 8192;

pub(super) struct Tail {
    pub text: Option<String>,
    pub truncated: bool,
    pub unavailable: Option<&'static str>,
    pub redactions: usize,
}

impl Tail {
    fn unavailable(reason: &'static str) -> Self {
        Self {
            text: None,
            truncated: false,
            unavailable: Some(reason),
            redactions: 0,
        }
    }
}

pub(super) fn read(
    path: &Path,
    max_lines: usize,
    home: Option<&str>,
    token: Option<&str>,
) -> Result<Tail, BuildError> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Tail::unavailable("missing"))
        }
        Err(_) => return Ok(Tail::unavailable("unreadable")),
    };
    let Ok(metadata) = file.metadata() else {
        return Ok(Tail::unavailable("unreadable"));
    };
    if !metadata.is_file() || metadata.uid() != unsafe { libc::geteuid() } || metadata.nlink() != 1
    {
        return Ok(Tail::unavailable("unreadable"));
    }
    let start = metadata.len().saturating_sub(MAX_TAIL_BYTES);
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err()
        || file
            .take(metadata.len() - start)
            .read_to_end(&mut bytes)
            .is_err()
    {
        return Ok(Tail::unavailable("unreadable"));
    }
    // A partial first line may start in the middle of a credential.
    let bytes = if start > 0 {
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(&[][..], |index| &bytes[index + 1..])
    } else {
        &bytes
    };
    let contents = String::from_utf8_lossy(bytes);
    let mut lines: Vec<_> = contents.lines().rev().take(max_lines + 1).collect();
    let mut truncated = start > 0 || lines.len() > max_lines;
    lines.truncate(max_lines);
    let mut kept = Vec::new();
    let mut size = 0usize;
    let mut redactions = 0usize;
    for line in lines {
        if contains_token(line, token) {
            return Err(BuildError::Token);
        }
        if line.len() > MAX_LINE_BYTES {
            truncated = true;
            continue;
        }
        let line = try_redact_text(line, home).map_err(|_| BuildError::Redaction)?;
        let next_size = size.saturating_add(line.text.len()).saturating_add(1);
        if next_size > MAX_TAIL_BYTES as usize {
            truncated = true;
            break;
        }
        size = next_size;
        kept.push(line.text);
        redactions = redactions.saturating_add(line.redactions);
    }
    let mut text = String::with_capacity(size);
    for line in kept.into_iter().rev() {
        text.push_str(&line);
        text.push('\n');
    }
    Ok(Tail {
        text: Some(text),
        truncated,
        unavailable: None,
        redactions,
    })
}
