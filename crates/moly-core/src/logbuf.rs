//! `logbuf` — Persistent offline store-and-forward ring-log spool built on `MolyFS v2`.
//!
//! Designed for intermittent IoT field deployments (Wi-Fi dropouts, solar duty cycles,
//! power cuts): records are appended as newline-delimited UTF-8 lines (`JSONL` / CSV)
//! up to a bounded byte cap (`DEFAULT_MAX_BYTES = 32 KiB`, max `65,408 B`). When full,
//! the oldest complete lines are evicted automatically; all writes inherit `MolyFS v2`'s
//! copy-on-write CRC32 power-loss safety with zero extra Flash partitions.

use alloc::string::String;
use alloc::vec::Vec;

use crate::fs;

/// Default on-chip spool file name in `MolyFS v2`.
pub const DEFAULT_SPOOL: &str = "spool.log";
/// Default ring-buffer byte cap (2 x 16 KiB `MolyFS v2` slots, leaving generous room for apps).
pub const DEFAULT_MAX_BYTES: usize = 32_768;

#[derive(Debug, Clone)]
pub struct LogBufStats {
    pub name: String,
    pub lines: usize,
    pub bytes: usize,
    pub max_bytes: usize,
    pub dropped_lines: usize,
}

fn resolve_name(name: &str) -> &str {
    let t = name.trim();
    if t.is_empty() {
        DEFAULT_SPOOL
    } else {
        t
    }
}

fn sanitize_line(line: &str) -> Result<String, &'static str> {
    let trimmed = line.trim_matches(|c| c == '\r' || c == '\n');
    if trimmed.is_empty() {
        return Err("logbuf line cannot be empty");
    }
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if ch == '\n' || ch == '\r' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

fn count_lines_bytes(data: &[u8]) -> usize {
    if data.is_empty() {
        return 0;
    }
    let mut n = 0usize;
    for chunk in data.split(|&b| b == b'\n') {
        if !chunk.is_empty() {
            n += 1;
        }
    }
    n
}

/// Append one record line to the persistent ring spool, evicting the oldest lines if needed.
pub fn push(name: &str, line: &str, max_bytes: usize) -> Result<LogBufStats, &'static str> {
    let fname = resolve_name(name);
    fs::validate_name(fname)?;
    let clean = sanitize_line(line)?;
    let cap = if max_bytes == 0 {
        DEFAULT_MAX_BYTES
    } else {
        max_bytes.clamp(64, fs::MAX_FILE_SIZE)
    };

    let (mut buf, existing_flags) = match fs::read(fname) {
        Ok((entry, data)) => (data, entry.flags),
        Err(_) => (Vec::new(), 0),
    };

    if !buf.is_empty() && !buf.ends_with(b"\n") {
        buf.push(b'\n');
    }

    // Truncate an oversized single line safely if it alone exceeds `cap - 1`.
    let max_single = cap.saturating_sub(1);
    let mut add_bytes = clean.as_bytes();
    if add_bytes.len() > max_single {
        let mut end = max_single;
        while end > 0 && !clean.is_char_boundary(end) {
            end -= 1;
        }
        add_bytes = &add_bytes[..end];
    }

    buf.extend_from_slice(add_bytes);
    buf.push(b'\n');

    let mut dropped = 0usize;
    while buf.len() > cap {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            if pos + 1 < buf.len() {
                buf.drain(..=pos);
                dropped += 1;
                continue;
            }
        }
        // Fallback: shouldn't happen since `add_bytes.len() + 1 <= cap`, but keep invariant airtight.
        let excess = buf.len() - cap;
        buf.drain(..excess);
        dropped += 1;
        break;
    }

    let flags = existing_flags & !fs::FLAG_BINARY;
    fs::write(fname, &buf, flags)?;

    Ok(LogBufStats {
        name: String::from(fname),
        lines: count_lines_bytes(&buf),
        bytes: buf.len(),
        max_bytes: cap,
        dropped_lines: dropped,
    })
}

/// Return current number of buffered lines in the spool (`0` if empty or missing).
pub fn count(name: &str) -> usize {
    let fname = resolve_name(name);
    match fs::read(fname) {
        Ok((_, data)) => count_lines_bytes(&data),
        Err(_) => 0,
    }
}

/// Inspect current spool size and buffered record count.
pub fn status(name: &str) -> LogBufStats {
    let fname = resolve_name(name);
    match fs::read(fname) {
        Ok((_, data)) => LogBufStats {
            name: String::from(fname),
            lines: count_lines_bytes(&data),
            bytes: data.len(),
            max_bytes: DEFAULT_MAX_BYTES,
            dropped_lines: 0,
        },
        Err(_) => LogBufStats {
            name: String::from(fname),
            lines: 0,
            bytes: 0,
            max_bytes: DEFAULT_MAX_BYTES,
            dropped_lines: 0,
        },
    }
}

/// Read up to `max_lines` oldest records (FIFO order) without removing them from Flash.
pub fn peek(name: &str, max_lines: usize) -> Result<Vec<String>, &'static str> {
    let fname = resolve_name(name);
    fs::validate_name(fname)?;
    if max_lines == 0 {
        return Ok(Vec::new());
    }
    let data = match fs::read(fname) {
        Ok((_, d)) => d,
        Err(_) => return Ok(Vec::new()),
    };
    let text = core::str::from_utf8(&data).map_err(|_| "logbuf file is not valid UTF-8")?;
    let mut out = Vec::new();
    for line in text.lines() {
        if !line.is_empty() {
            out.push(String::from(line));
            if out.len() >= max_lines {
                break;
            }
        }
    }
    Ok(out)
}

/// Atomically remove the oldest `n` committed records from the spool.
/// Deletes the underlying `MolyFS` file cleanly when the spool becomes empty.
pub fn pop(name: &str, n: usize) -> Result<usize, &'static str> {
    let fname = resolve_name(name);
    fs::validate_name(fname)?;
    if n == 0 {
        return Ok(0);
    }
    let (entry, data) = match fs::read(fname) {
        Ok(pair) => pair,
        Err(_) => return Ok(0),
    };

    let mut removed = 0usize;
    let mut offset = 0usize;
    while removed < n && offset < data.len() {
        match data[offset..].iter().position(|&b| b == b'\n') {
            Some(rel) => {
                if rel > 0 {
                    removed += 1;
                }
                offset += rel + 1;
            }
            None => {
                if offset < data.len() {
                    removed += 1;
                }
                offset = data.len();
            }
        }
    }

    if removed == 0 {
        return Ok(0);
    }

    let remaining = &data[offset..];
    if count_lines_bytes(remaining) == 0 {
        let _ = fs::delete(fname);
    } else {
        fs::write(fname, remaining, entry.flags & !fs::FLAG_BINARY)?;
    }
    Ok(removed)
}

/// Erase all buffered records from the spool file. Returns the number of records cleared.
pub fn clear(name: &str) -> Result<usize, &'static str> {
    let fname = resolve_name(name);
    fs::validate_name(fname)?;
    let prev = count(fname);
    if fs::get_entry(fname).is_some() {
        fs::delete(fname)?;
    }
    Ok(prev)
}
