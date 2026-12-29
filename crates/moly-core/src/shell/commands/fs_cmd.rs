//! Flash KV store, MolyFS v2 file management, Base64 transfer, and Wasm32 `.mapp` commands.

use alloc::string::String;
use alloc::vec::Vec;

use crate::fs;
use crate::kv;
use crate::logbuf;
use crate::net;
use crate::uart;
use crate::println;

pub(super) fn cmd_kv(rest: &str) {
    let mut parts = rest.splitn(3, char::is_whitespace);
    let sub = parts.next().unwrap_or("");
    let a1 = parts.next().unwrap_or("").trim();
    let a2 = parts.next().unwrap_or("").trim();

    match sub {
        "" | "list" => {
            let items = kv::list();
            if items.is_empty() {
                println!("[kv] Store is empty (Flash NVS ready; try 'kv set node moly-01')");
            } else {
                println!("[kv] {} persisted key(s) in Flash:", items.len());
                for (k, v) in items {
                    println!("  {} = {}", k, v);
                }
            }
        }
        "get" => {
            if a1.is_empty() {
                println!("Usage: kv get <key>");
                return;
            }
            match kv::get(a1) {
                Some(v) => println!("{} = {}", a1, v),
                None => println!("[kv] Key '{}' not found", a1),
            }
        }
        "set" => {
            if a1.is_empty() || a2.is_empty() {
                println!("Usage: kv set <key> <value>");
                return;
            }
            match kv::set(a1, a2) {
                Ok(()) => println!("[kv] Saved to Flash: {} = {}", a1, a2),
                Err(e) => println!("[kv] Error: {}", e),
            }
        }
        "del" | "rm" => {
            if a1.is_empty() {
                println!("Usage: kv del <key>");
                return;
            }
            match kv::del(a1) {
                Ok(true) => println!("[kv] Deleted '{}' from Flash", a1),
                Ok(false) => println!("[kv] Key '{}' not found", a1),
                Err(e) => println!("[kv] Error: {}", e),
            }
        }
        "status" => {
            let st = kv::stats();
            if st.num_slots == 0 {
                println!("[kv] Flash KV unsupported on this board");
            } else {
                let mode = if st.num_slots >= 2 {
                    "rotating COW (power-loss-safe)"
                } else {
                    "single-sector"
                };
                match st.active_slot {
                    Some(slot) => {
                        let off = st.base + (slot as u32) * 4096;
                        println!(
                            "[kv] MKV2 {}-sector {} | slot={}/{} @ 0x{:04x} | seq={} | keys={}",
                            st.num_slots, mode, slot, st.num_slots, off, st.seq, st.key_count
                        );
                    }
                    None => println!(
                        "[kv] MKV2 {}-sector {} | unformatted @ 0x{:04x} | keys=0",
                        st.num_slots, mode, st.base
                    ),
                }
            }
        }
        "clear" => match kv::clear() {
            Ok(()) => println!("[kv] Cleared Flash KV store"),
            Err(e) => println!("[kv] Error: {}", e),
        },
        _ => println!("Usage: kv [list | status | get <k> | set <k> <v> | del <k> | clear]"),
    }
}


pub(super) fn cmd_fs(rest: &str) {
    let mut parts = rest.splitn(2, char::is_whitespace);
    let sub = parts.next().unwrap_or("");
    let arg = parts.next().unwrap_or("").trim();

    match sub {
        "" | "ls" => cmd_fs_ls(arg == "--raw"),
        "cat" => cmd_fs_cat(arg),
        "rm" | "del" => cmd_fs_rm(arg),
        "mv" => cmd_fs_mv(arg),
        "cp" => cmd_fs_cp(arg),
        "write" => cmd_fs_write(arg, false),
        "append" => cmd_fs_write(arg, true),
        "run" => {
            if arg.is_empty() {
                println!("Usage: fs run <filename>");
                return;
            }
            let is_bin = fs::get_entry(arg).is_some_and(|e| e.is_binary())
                || arg.ends_with(".mapp")
                || arg.ends_with(".wasm");
            let launch: Result<usize, &'static str> = if is_bin {
                #[cfg(feature = "mapp")]
                {
                    crate::mapp::run_file_bg(arg)
                }
                #[cfg(not(feature = "mapp"))]
                {
                    Err("binary .mapp execution requires `mapp` kernel feature")
                }
            } else {
                #[cfg(feature = "repl")]
                {
                    crate::repl::run_file_bg(arg)
                }
                #[cfg(not(feature = "repl"))]
                {
                    Err("script .moly execution requires `repl` kernel feature")
                }
            };
            match launch {
                Ok(id) => println!(
                    "\x1b[32m[fs]\x1b[0m Spawned '{}' as background task #{}",
                    arg, id
                ),
                Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
            }
        }
        "exec" => {
            if arg.is_empty() {
                println!("Usage: fs exec <filename>");
                return;
            }
            let is_bin = fs::get_entry(arg).is_some_and(|e| e.is_binary())
                || arg.ends_with(".mapp")
                || arg.ends_with(".wasm");
            if is_bin {
                #[cfg(feature = "mapp")]
                match crate::mapp::run_file_fg(arg) {
                    Ok((code, ram)) => println!(
                        "\x1b[32m[mapp]\x1b[0m '{}' exited cleanly (code={}, sandbox={} B)",
                        arg, code, ram
                    ),
                    Err(e) => println!("\x1b[31m[mapp] Trapped:\x1b[0m {}", e),
                }
                #[cfg(not(feature = "mapp"))]
                println!("\x1b[31m[fs] Error:\x1b[0m binary .mapp requires `mapp` kernel feature");
            } else {
                #[cfg(feature = "repl")]
                match crate::repl::run_file_fg(arg) {
                    Ok(val) => {
                        if !matches!(val, crate::repl::eval::Val::Unit) {
                            println!("\x1b[36m=>\x1b[0m {}", val);
                        }
                    }
                    Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
                }
                #[cfg(not(feature = "repl"))]
                println!("\x1b[31m[fs] Error:\x1b[0m script .moly requires `repl` kernel feature");
            }
        }
        "auto" => {
            let mut it = arg.split_whitespace();
            let Some(name) = it.next() else {
                println!("Usage: fs auto <filename> <on|off>");
                return;
            };
            let enable = match it.next() {
                Some("on" | "1" | "true") => true,
                Some("off" | "0" | "false") => false,
                _ => {
                    println!("Usage: fs auto <filename> <on|off>");
                    return;
                }
            };
            match fs::set_autorun(name, enable) {
                Ok(e) => println!(
                    "\x1b[32m[fs]\x1b[0m '{}' autorun = {} (MFS_AUTO_OK)",
                    e.name,
                    if e.is_autorun() { "ON" } else { "OFF" }
                ),
                Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {} (MFS_ERR)", e),
            }
        }
        "format" => match fs::format() {
            Ok(n) => println!("\x1b[33m[fs]\x1b[0m Formatted MolyFS ({} file(s) erased)", n),
            Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
        },
        "upload" => cmd_fs_upload(arg),
        "download" => cmd_fs_download(arg),
        "fetch" => {
            let mut it = arg.split_whitespace();
            let (Some(url), Some(name)) = (it.next(), it.next()) else {
                println!("Usage: fs fetch <http(s)://...> <filename>");
                return;
            };
            match net::fetch_to_fs(url, name) {
                Ok(e) => println!(
                    "\x1b[32m[fs]\x1b[0m Fetched '{}' ({} B, CRC32={:08X})",
                    e.name, e.size, e.crc32
                ),
                Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
            }
        }
        _ => {
            println!("Usage: fs ls|cat|write|append|mv|cp|rm|run|exec|auto|fetch|format|upload|download");
        }
    }
}

pub(super) fn cmd_fs_ls(raw: bool) {
    let st = fs::stats();
    let entries = fs::list();

    if raw {
        println!("MFS_LS_BEGIN");
        println!(
            "S {} {} {} {}",
            st.used_slots, st.max_slots, st.used_bytes, st.total_bytes
        );
        for e in &entries {
            println!("F {} {} {} {:08X}", e.name, e.size, e.flags, e.crc32);
        }
        println!("MFS_LS_END");
        return;
    }

    println!(
        "\x1b[1;36m=== MolyFS ({} files, {}/{} slots | {} B / {} KiB @ 0x{:06x}) ===\x1b[0m",
        st.file_count,
        st.used_slots,
        st.max_slots,
        st.used_bytes,
        st.total_bytes / 1024,
        st.base
    );
    if entries.is_empty() {
        println!("  (empty — upload .moly files via Moly Studio or `fs upload`)");
        return;
    }
    println!("{:<28} {:<8} {:<6} {:<7} CRC32", "NAME", "SIZE", "TYPE", "AUTO");
    println!("-------------------------------------------------------------");
    for e in &entries {
        let ty = if e.is_binary() { "BIN" } else { "MOLY" };
        let auto = if e.is_autorun() { "YES" } else { "-" };
        println!(
            "{:<28} {:<8} {:<6} {:<7} {:08X}",
            e.name, e.size, ty, auto, e.crc32
        );
    }
}

pub(super) fn cmd_fs_cat(name: &str) {
    if name.is_empty() {
        println!("Usage: cat <filename>");
        return;
    }
    match fs::read_text(name) {
        Ok((_, text)) => println!("{}", text),
        Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
    }
}

pub(super) fn cmd_fs_rm(name: &str) {
    if name.is_empty() {
        println!("Usage: rm <filename>");
        return;
    }
    match fs::delete(name) {
        Ok(()) => println!("\x1b[32m[fs]\x1b[0m Deleted '{}' (MFS_RM_OK)", name),
        Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {} (MFS_ERR)", e),
    }
}

pub(super) fn cmd_fs_mv(arg: &str) {
    let mut it = arg.split_whitespace();
    let (Some(old), Some(new)) = (it.next(), it.next()) else {
        println!("Usage: mv <old_name> <new_name>");
        return;
    };
    match fs::rename(old, new) {
        Ok(e) => println!("\x1b[32m[fs]\x1b[0m Renamed '{}' -> '{}' ({} B)", old, e.name, e.size),
        Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
    }
}

pub(super) fn cmd_fs_cp(arg: &str) {
    let mut it = arg.split_whitespace();
    let (Some(src), Some(dst)) = (it.next(), it.next()) else {
        println!("Usage: cp <src_name> <dst_name>");
        return;
    };
    match fs::copy(src, dst) {
        Ok(e) => println!("\x1b[32m[fs]\x1b[0m Copied '{}' -> '{}' ({} B)", src, e.name, e.size),
        Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
    }
}

pub(super) fn cmd_fs_write(arg: &str, is_append: bool) {
    let mut parts = arg.splitn(2, char::is_whitespace);
    let name = parts.next().unwrap_or("").trim();
    let raw_text = parts.next().unwrap_or("");
    if name.is_empty() {
        println!("Usage: {} <filename> <text>", if is_append { "append" } else { "write" });
        return;
    }
    // Support basic \n and \t escapes in shell write/append for easy CLI logging
    let mut text = String::new();
    let mut chars = raw_text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => text.push('\n'),
                Some('t') => text.push('\t'),
                Some('\\') => text.push('\\'),
                Some(other) => {
                    text.push('\\');
                    text.push(other);
                }
                None => text.push('\\'),
            }
        } else {
            text.push(c);
        }
    }
    if is_append && !text.ends_with('\n') {
        text.push('\n');
    }
    let res = if is_append {
        fs::append(name, text.as_bytes())
    } else {
        let flags = fs::get_entry(name).map(|e| e.flags).unwrap_or(0);
        fs::write(name, text.as_bytes(), flags)
    };
    match res {
        Ok(e) => println!(
            "\x1b[32m[fs]\x1b[0m {} '{}' ({} B total)",
            if is_append { "Appended to" } else { "Wrote" },
            e.name,
            e.size
        ),
        Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
    }
}

fn read_protocol_line() -> Result<String, &'static str> {
    let mut line = String::new();
    loop {
        let b = uart::read_console_byte();
        match b {
            0x03 => return Err("aborted (Ctrl+C)"),
            b'\n' => return Ok(line),
            0x20..=0x7E => {
                if line.len() < 256 {
                    line.push(b as char);
                }
            }
            _ => {}
        }
    }
}

fn cmd_fs_upload(arg: &str) {
    let mut it = arg.split_whitespace();
    let Some(name) = it.next() else {
        println!("MFS_ERR usage: fs upload <name> [flags]");
        return;
    };
    let flags: u16 = match it.next() {
        Some(s) => match s.parse() {
            Ok(v) => v,
            Err(_) => {
                println!("MFS_ERR invalid flags");
                return;
            }
        },
        None => 0,
    };
    if let Err(e) = fs::validate_name(name) {
        println!("MFS_ERR {}", e);
        return;
    }

    println!("MFS_UPLOAD_READY");
    let mut data: Vec<u8> = Vec::new();
    let expected_crc: u32;

    loop {
        let line = match read_protocol_line() {
            Ok(l) => l,
            Err(e) => {
                println!("MFS_ERR {}", e);
                return;
            }
        };
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t == "ABORT" {
            println!("MFS_ERR aborted");
            return;
        }
        if let Some(hex_crc) = t.strip_prefix("EOF ") {
            match u32::from_str_radix(hex_crc.trim(), 16) {
                Ok(v) => {
                    expected_crc = v;
                    break;
                }
                Err(_) => {
                    println!("MFS_ERR invalid EOF CRC32");
                    return;
                }
            }
        }
        if let Err(e) = fs::b64_decode_into(t, &mut data) {
            println!("MFS_ERR {}", e);
            return;
        }
        if data.len() > fs::MAX_FILE_SIZE {
            println!("MFS_ERR file exceeds {} B limit", fs::MAX_FILE_SIZE);
            return;
        }
    }

    let actual_crc = fs::crc32(&data);
    if actual_crc != expected_crc {
        println!(
            "MFS_ERR crc32 mismatch (got {:08X}, expected {:08X})",
            actual_crc, expected_crc
        );
        return;
    }

    let final_flags = if data.starts_with(b"\0asm") || name.ends_with(".mapp") || name.ends_with(".wasm") {
        flags | fs::FLAG_BINARY
    } else {
        flags
    };

    match fs::write(name, &data, final_flags) {
        Ok(entry) => println!(
            "MFS_UPLOAD_OK {} {} {} {:08X}",
            entry.name, entry.size, entry.flags, entry.crc32
        ),
        Err(e) => println!("MFS_ERR {}", e),
    }
}

#[cfg(feature = "mapp")]
pub(super) fn cmd_mapp(rest: &str) {
    let mut parts = rest.split_whitespace();
    let sub = parts.next().unwrap_or("");
    match sub {
        "run" => {
            let Some(name) = parts.next() else {
                println!("Usage: mapp run <file.mapp>");
                return;
            };
            match crate::mapp::run_file_bg(name) {
                Ok(id) => println!(
                    "\x1b[32m[mapp]\x1b[0m Spawned sandboxed Wasm32 app '{}' as task #{}",
                    name, id
                ),
                Err(e) => println!("\x1b[31m[mapp] Error:\x1b[0m {}", e),
            }
        }
        "exec" => {
            let Some(name) = parts.next() else {
                println!("Usage: mapp exec <file.mapp>");
                return;
            };
            match crate::mapp::run_file_fg(name) {
                Ok((code, ram)) => println!(
                    "\x1b[32m[mapp]\x1b[0m '{}' exited cleanly (code={}, sandbox={} B)",
                    name, code, ram
                ),
                Err(e) => println!("\x1b[31m[mapp] Trapped:\x1b[0m {}", e),
            }
        }
        "info" => {
            let Some(name) = parts.next() else {
                println!("Usage: mapp info <file.mapp>");
                return;
            };
            match fs::read(name) {
                Ok((_, data)) => match crate::mapp::inspect(&data) {
                    Ok(i) => {
                        println!("\x1b[1;36m=== MolyApp (Wasm32) Info: {} ===\x1b[0m", name);
                        println!("  Binary Size : {} B", i.size_bytes);
                        println!("  Entrypoint  : {}", i.entry_export.as_deref().unwrap_or("(none)"));
                        println!("  Functions   : {} local, {} host imports", i.functions, i.imports);
                        println!("  Linear Mem  : {} page(s) ({} KiB logical)", i.mem_pages, i.mem_pages * 64);
                    }
                    Err(e) => println!("\x1b[31m[mapp] Error:\x1b[0m {}", e),
                },
                Err(e) => println!("\x1b[31m[mapp] Error:\x1b[0m {}", e),
            }
        }
        "stream" => {
            // Cross-architecture RAM stream loader (works even on RAM-only boards without Flash!)
            let name = parts.next().unwrap_or("app.mapp");
            let bg = matches!(parts.next(), Some("bg" | "1" | "true"));

            println!("MAPP_STREAM_READY");
            let mut data: Vec<u8> = Vec::new();
            let expected_crc: u32;

            loop {
                let line = match read_protocol_line() {
                    Ok(l) => l,
                    Err(e) => {
                        println!("MAPP_ERR {}", e);
                        return;
                    }
                };
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                if t == "ABORT" {
                    println!("MAPP_ERR aborted");
                    return;
                }
                if let Some(hex_crc) = t.strip_prefix("EOF ") {
                    match u32::from_str_radix(hex_crc.trim(), 16) {
                        Ok(v) => {
                            expected_crc = v;
                            break;
                        }
                        Err(_) => {
                            println!("MAPP_ERR invalid EOF CRC32");
                            return;
                        }
                    }
                }
                if let Err(e) = fs::b64_decode_into(t, &mut data) {
                    println!("MAPP_ERR {}", e);
                    return;
                }
                if data.len() > fs::MAX_FILE_SIZE {
                    println!("MAPP_ERR binary exceeds {} B limit", fs::MAX_FILE_SIZE);
                    return;
                }
            }

            let actual_crc = fs::crc32(&data);
            if actual_crc != expected_crc {
                println!(
                    "MAPP_ERR crc32 mismatch (got {:08X}, expected {:08X})",
                    actual_crc, expected_crc
                );
                return;
            }

            if bg {
                match crate::mapp::run_bytes_bg(name, data) {
                    Ok(id) => println!("MAPP_OK bg task #{}", id),
                    Err(e) => println!("MAPP_ERR {}", e),
                }
            } else {
                match crate::mapp::run_bytes_fg(name, &data) {
                    Ok((code, ram)) => println!("MAPP_OK exit={} sandbox={}B", code, ram),
                    Err(e) => println!("MAPP_TRAP {}", e),
                }
            }
        }
        _ => println!("Usage: mapp run <file> | mapp exec <file> | mapp info <file> | mapp stream <name> [bg]"),
    }
}


#[cfg(not(feature = "mapp"))]
pub(super) fn cmd_mapp(_rest: &str) {
    println!("\x1b[31m[mapp]\x1b[0m Wasm32 runtime disabled in this kernel build (`--features mapp`)");
}

fn cmd_fs_download(name: &str) {
    if name.is_empty() {
        println!("MFS_ERR usage: fs download <name>");
        return;
    }
    match fs::read(name) {
        Ok((entry, data)) => {
            println!(
                "MFS_DL_BEGIN {} {} {} {:08X}",
                entry.name, entry.size, entry.flags, entry.crc32
            );
            let encoded = fs::b64_encode(&data);
            for chunk in encoded.as_bytes().chunks(76) {
                if let Ok(s) = core::str::from_utf8(chunk) {
                    println!("{}", s);
                }
            }
            println!("MFS_DL_END");
        }
        Err(e) => println!("MFS_ERR {}", e),
    }
}

pub(super) fn cmd_logbuf(rest: &str) {
    let mut parts = rest.splitn(2, char::is_whitespace);
    let sub = parts.next().unwrap_or("");
    let arg = parts.next().unwrap_or("").trim();

    match sub {
        "" | "status" => {
            let file = if arg.is_empty() {
                logbuf::DEFAULT_SPOOL
            } else {
                arg
            };
            let st = logbuf::status(file);
            println!(
                "\x1b[1;36m[logbuf]\x1b[0m '{}' : {} record(s) | {} / {} B",
                st.name, st.lines, st.bytes, st.max_bytes
            );
        }
        "push" => {
            if arg.is_empty() {
                println!("Usage: logbuf push <line>  (or: logbuf push @<file> <line>)");
                return;
            }
            let (file, line) = if let Some(rest_f) = arg.strip_prefix('@') {
                let mut it = rest_f.splitn(2, char::is_whitespace);
                let f = it.next().unwrap_or(logbuf::DEFAULT_SPOOL);
                let l = it.next().unwrap_or("").trim();
                (f, l)
            } else {
                (logbuf::DEFAULT_SPOOL, arg)
            };
            match logbuf::push(file, line, logbuf::DEFAULT_MAX_BYTES) {
                Ok(st) => {
                    if st.dropped_lines > 0 {
                        println!(
                            "\x1b[32m[logbuf]\x1b[0m Pushed -> '{}' ({} records, {} B, wrapped -{} oldest)",
                            st.name, st.lines, st.bytes, st.dropped_lines
                        );
                    } else {
                        println!(
                            "\x1b[32m[logbuf]\x1b[0m Pushed -> '{}' ({} records, {} B)",
                            st.name, st.lines, st.bytes
                        );
                    }
                }
                Err(e) => println!("\x1b[31m[logbuf] Error:\x1b[0m {}", e),
            }
        }
        "peek" => {
            let mut it = arg.split_whitespace();
            let (n, file) = match it.next() {
                None => (8usize, logbuf::DEFAULT_SPOOL),
                Some(tok) => match tok.parse::<usize>() {
                    Ok(cnt) => (cnt.clamp(1, 64), it.next().unwrap_or(logbuf::DEFAULT_SPOOL)),
                    Err(_) => (8usize, tok),
                },
            };
            match logbuf::peek(file, n) {
                Ok(lines) if lines.is_empty() => {
                    println!("[logbuf] '{}' is empty", file);
                }
                Ok(lines) => {
                    println!("[logbuf] Oldest {} record(s) in '{}':", lines.len(), file);
                    for (idx, l) in lines.iter().enumerate() {
                        println!("  [{}] {}", idx + 1, l);
                    }
                }
                Err(e) => println!("\x1b[31m[logbuf] Error:\x1b[0m {}", e),
            }
        }
        "pop" => {
            let mut it = arg.split_whitespace();
            let (n, file) = match it.next() {
                None => (1usize, logbuf::DEFAULT_SPOOL),
                Some(tok) => match tok.parse::<usize>() {
                    Ok(cnt) => (cnt, it.next().unwrap_or(logbuf::DEFAULT_SPOOL)),
                    Err(_) => (1usize, tok),
                },
            };
            match logbuf::pop(file, n) {
                Ok(removed) => println!(
                    "\x1b[32m[logbuf]\x1b[0m Popped {} record(s) from '{}' ({} remaining)",
                    removed,
                    file,
                    logbuf::count(file)
                ),
                Err(e) => println!("\x1b[31m[logbuf] Error:\x1b[0m {}", e),
            }
        }
        "clear" => {
            let file = if arg.is_empty() {
                logbuf::DEFAULT_SPOOL
            } else {
                arg
            };
            match logbuf::clear(file) {
                Ok(n) => println!(
                    "\x1b[33m[logbuf]\x1b[0m Cleared '{}' ({} record(s) removed)",
                    file, n
                ),
                Err(e) => println!("\x1b[31m[logbuf] Error:\x1b[0m {}", e),
            }
        }
        _ => println!(
            "Usage: logbuf status [file] | push [@file] <line> | peek [n] [file] | pop [n] [file] | clear [file]"
        ),
    }
}

