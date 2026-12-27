//! Structured JSONL telemetry event emitter for research & host pipelines.
//!
//! Emits compact single-line JSON records stamped with monotonic microseconds
//! (`{"ts_us":...,"topic":"...","data":...}`) directly over console serial so
//! Python DES simulators, Pandas, or Moly Studio can parse live sensor streams.

use alloc::string::String;
use core::fmt::Write;

use crate::{println, time};

fn push_json_escaped(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Format a JSONL event with a scalar string or numeric JSON value.
pub fn format_scalar(topic: &str, val_json: &str) -> String {
    let mut s = String::with_capacity(72 + topic.len() + val_json.len());
    let _ = write!(s, "{{\"ts_us\":{}", time::now_us());
    if time::is_synced() {
        let _ = write!(s, ",\"epoch_s\":{}", time::epoch_s());
    }
    s.push_str(",\"topic\":");
    push_json_escaped(&mut s, topic);
    s.push_str(",\"val\":");
    s.push_str(val_json);
    s.push('}');
    s
}

/// Format a JSONL event carrying key-value pairs (`(key, preformatted_json_val)`).
pub fn format_kv(topic: &str, pairs: &[(&str, &str)]) -> String {
    let mut s = String::with_capacity(112 + topic.len());
    let _ = write!(s, "{{\"ts_us\":{}", time::now_us());
    if time::is_synced() {
        let _ = write!(s, ",\"epoch_s\":{}", time::epoch_s());
    }
    s.push_str(",\"topic\":");
    push_json_escaped(&mut s, topic);
    for (k, v_json) in pairs {
        s.push(',');
        push_json_escaped(&mut s, k);
        s.push(':');
        s.push_str(v_json);
    }
    s.push('}');
    s
}

pub fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    push_json_escaped(&mut out, s);
    out
}

pub fn emit_line(json_line: &str) {
    println!("{}", json_line);
}
