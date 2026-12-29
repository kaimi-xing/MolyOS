//! Lightweight evaluator for Moly OS's Rust-Lite hardware REPL.
//!
//! Directly invokes `moly_core::{gpio, uart1, time, task}` with instant `Ctrl+C`
//! cancellation in foreground mode and true preemptive `spawn("name", { ... })`
//! task launching into the kernel scheduler.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicU16, Ordering};

use crate::adc;
use crate::evt;
use crate::fs;
use crate::gpio;
use crate::hal::{GpioEdge, GpioMode};
use crate::i2c;
use crate::ipc::{self, IpcMsg};
use crate::json::{self, JsonVal};
use crate::kv;
use crate::net;
use crate::pwm;
use crate::repl::ast::{BinOp, Expr, Stmt, UnOp};
use crate::spi;
use crate::sync::IrqSpinLock;
use crate::sys;
use crate::task::{self, TaskState};
use crate::time;
use crate::uart1;
use crate::{print, println};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Val {
    Unit,
    Int(i64),
    Bool(bool),
    Str(String),
}

impl fmt::Display for Val {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Val::Unit => write!(f, "()"),
            Val::Int(n) => write!(f, "{}", n),
            Val::Bool(b) => write!(f, "{}", b),
            Val::Str(s) => write!(f, "\"{}\"", s),
        }
    }
}

impl Val {
    fn as_i64(&self) -> Result<i64, &'static str> {
        match self {
            Val::Int(n) => Ok(*n),
            Val::Bool(b) => Ok(if *b { 1 } else { 0 }),
            _ => Err("expected integer value"),
        }
    }

    fn as_bool(&self) -> Result<bool, &'static str> {
        match self {
            Val::Bool(b) => Ok(*b),
            Val::Int(n) => Ok(*n != 0),
            _ => Err("expected boolean or integer value"),
        }
    }

    fn as_str(&self) -> Result<&str, &'static str> {
        match self {
            Val::Str(s) => Ok(s.as_str()),
            _ => Err("expected string value"),
        }
    }
}

#[derive(Clone)]
struct FuncDef {
    params: Vec<String>,
    body: Vec<Stmt>,
}

const MAX_CALL_DEPTH: usize = 16;
const MAX_IMPORT_DEPTH: usize = 4;

#[derive(Clone)]
pub struct Env {
    vars: BTreeMap<String, Val>,
    funcs: BTreeMap<String, FuncDef>,
    call_depth: usize,
    import_depth: usize,
}

impl Env {
    pub fn new() -> Self {
        Self {
            vars: BTreeMap::new(),
            funcs: BTreeMap::new(),
            call_depth: 0,
            import_depth: 0,
        }
    }

    pub fn vars(&self) -> &BTreeMap<String, Val> {
        &self.vars
    }
}

enum Flow {
    Normal(Val),
    Break,
    Return(Val),
}

pub fn eval_stmts(
    stmts: &[Stmt],
    env: &mut Env,
    cancel: Option<&AtomicBool>,
) -> Result<Val, &'static str> {
    match exec_block(stmts, env, cancel)? {
        Flow::Normal(v) | Flow::Return(v) => Ok(v),
        Flow::Break => Err("'break' used outside of a loop"),
    }
}

fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), &'static str> {
    if let Some(flag) = cancel {
        if flag.load(Ordering::Acquire) {
            return Err("interrupted (Ctrl+C)");
        }
    }
    if task::is_current_cancelled() {
        return Err("task cancelled");
    }
    Ok(())
}

fn exec_block(
    stmts: &[Stmt],
    env: &mut Env,
    cancel: Option<&AtomicBool>,
) -> Result<Flow, &'static str> {
    let mut last = Val::Unit;
    for stmt in stmts {
        check_cancel(cancel)?;
        match exec_stmt(stmt, env, cancel)? {
            Flow::Normal(v) => last = v,
            Flow::Break => return Ok(Flow::Break),
            Flow::Return(v) => return Ok(Flow::Return(v)),
        }
    }
    Ok(Flow::Normal(last))
}

fn exec_stmt(
    stmt: &Stmt,
    env: &mut Env,
    cancel: Option<&AtomicBool>,
) -> Result<Flow, &'static str> {
    match stmt {
        Stmt::Let { name, expr } => {
            let v = eval_expr(expr, env, cancel)?;
            env.vars.insert(name.clone(), v);
            Ok(Flow::Normal(Val::Unit))
        }
        Stmt::Assign { name, expr } => {
            if !env.vars.contains_key(name) {
                return Err("undefined variable (use 'let x = ...' to define)");
            }
            let v = eval_expr(expr, env, cancel)?;
            env.vars.insert(name.clone(), v);
            Ok(Flow::Normal(Val::Unit))
        }
        Stmt::Expr(expr) => {
            let v = eval_expr(expr, env, cancel)?;
            Ok(Flow::Normal(v))
        }
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            let c = eval_expr(cond, env, cancel)?.as_bool()?;
            if c {
                exec_block(then_body, env, cancel)
            } else if !else_body.is_empty() {
                exec_block(else_body, env, cancel)
            } else {
                Ok(Flow::Normal(Val::Unit))
            }
        }
        Stmt::ForRange {
            var,
            start,
            end,
            body,
        } => {
            let s = eval_expr(start, env, cancel)?.as_i64()?;
            let e = eval_expr(end, env, cancel)?.as_i64()?;
            let mut cur = s;
            while cur < e {
                check_cancel(cancel)?;
                env.vars.insert(var.clone(), Val::Int(cur));
                match exec_block(body, env, cancel)? {
                    Flow::Normal(_) => {}
                    Flow::Break => break,
                    Flow::Return(v) => return Ok(Flow::Return(v)),
                }
                cur = cur.wrapping_add(1);
            }
            Ok(Flow::Normal(Val::Unit))
        }
        Stmt::While { cond, body } => {
            while eval_expr(cond, env, cancel)?.as_bool()? {
                check_cancel(cancel)?;
                match exec_block(body, env, cancel)? {
                    Flow::Normal(_) => {}
                    Flow::Break => break,
                    Flow::Return(v) => return Ok(Flow::Return(v)),
                }
            }
            Ok(Flow::Normal(Val::Unit))
        }
        Stmt::Loop { body } => {
            loop {
                check_cancel(cancel)?;
                match exec_block(body, env, cancel)? {
                    Flow::Normal(_) => {}
                    Flow::Break => break,
                    Flow::Return(v) => return Ok(Flow::Return(v)),
                }
            }
            Ok(Flow::Normal(Val::Unit))
        }
        Stmt::Break => Ok(Flow::Break),
        Stmt::FnDef { name, params, body } => {
            env.funcs.insert(
                name.clone(),
                FuncDef {
                    params: params.clone(),
                    body: body.clone(),
                },
            );
            Ok(Flow::Normal(Val::Unit))
        }
        Stmt::Return(expr_opt) => {
            let v = match expr_opt {
                Some(e) => eval_expr(e, env, cancel)?,
                None => Val::Unit,
            };
            Ok(Flow::Return(v))
        }
        Stmt::TryCatch {
            try_body,
            err_var,
            catch_body,
        } => match exec_block(try_body, env, cancel) {
            Ok(flow) => Ok(flow),
            Err(err) => {
                // Never swallow Ctrl+C or cooperative task kill cancellations!
                if cancel.is_some_and(|f| f.load(Ordering::Acquire))
                    || task::is_current_cancelled()
                    || err == "interrupted (Ctrl+C)"
                    || err == "task cancelled"
                {
                    return Err(err);
                }
                if let Some(var_name) = err_var {
                    env.vars.insert(var_name.clone(), Val::Str(String::from(err)));
                }
                exec_block(catch_body, env, cancel)
            }
        },
        Stmt::Spawn { name, body } => {
            let name_val = eval_expr(name, env, cancel)?;
            let name_str = name_val.as_str()?;
            let task_name = String::from(name_str);
            let cloned_body = body.clone();
            let mut child_env = env.clone();

            let id = task::spawn_cancelable_fn(name_str, task::PRIO_NORMAL, 4096, move || {
                if let Err(err) = eval_stmts(&cloned_body, &mut child_env, None) {
                    if !task::is_current_cancelled() {
                        println!("\r\x1b[31m[repl task '{}'] Error:\x1b[0m {}", task_name, err);
                    }
                }
            })?;
            println!(
                "\x1b[32m[spawn]\x1b[0m Launched background REPL task #{} (use 'task::ps()' / 'task::kill({})')",
                id, id
            );
            Ok(Flow::Normal(Val::Int(id as i64)))
        }
    }
}

fn eval_expr(
    expr: &Expr,
    env: &mut Env,
    cancel: Option<&AtomicBool>,
) -> Result<Val, &'static str> {
    match expr {
        Expr::Int(n) => Ok(Val::Int(*n)),
        Expr::Bool(b) => Ok(Val::Bool(*b)),
        Expr::Str(s) => Ok(Val::Str(s.clone())),
        Expr::Var(name) => {
            if let Some(v) = env.vars.get(name) {
                return Ok(v.clone());
            }
            // Built-in GPIO mode keywords usable without quotes (e.g. `gpio::mode(8, out)`)
            match name.as_str() {
                "out" | "output" | "in" | "input" | "pu" | "pullup" | "pd" | "pulldown" => {
                    Ok(Val::Str(name.clone()))
                }
                _ => Err("undefined variable"),
            }
        }
        Expr::Unary { op, expr } => {
            let v = eval_expr(expr, env, cancel)?;
            match op {
                UnOp::Neg => Ok(Val::Int(v.as_i64()?.checked_neg().ok_or("overflow")?)),
                UnOp::Not => Ok(Val::Bool(!v.as_bool()?)),
                UnOp::BitNot => Ok(Val::Int(!v.as_i64()?)),
            }
        }
        Expr::Binary { op, lhs, rhs } => {
            match op {
                BinOp::And => {
                    let l = eval_expr(lhs, env, cancel)?.as_bool()?;
                    if !l {
                        return Ok(Val::Bool(false));
                    }
                    return Ok(Val::Bool(eval_expr(rhs, env, cancel)?.as_bool()?));
                }
                BinOp::Or => {
                    let l = eval_expr(lhs, env, cancel)?.as_bool()?;
                    if l {
                        return Ok(Val::Bool(true));
                    }
                    return Ok(Val::Bool(eval_expr(rhs, env, cancel)?.as_bool()?));
                }
                _ => {}
            }

            let lv = eval_expr(lhs, env, cancel)?;
            let rv = eval_expr(rhs, env, cancel)?;

            match op {
                BinOp::Add => match (lv, rv) {
                    (Val::Int(a), Val::Int(b)) => Ok(Val::Int(a.checked_add(b).ok_or("overflow")?)),
                    (Val::Str(mut a), Val::Str(b)) => {
                        a.push_str(&b);
                        Ok(Val::Str(a))
                    }
                    _ => Err("invalid operands for '+'"),
                },
                BinOp::Sub => Ok(Val::Int(
                    lv.as_i64()?.checked_sub(rv.as_i64()?).ok_or("overflow")?,
                )),
                BinOp::Mul => Ok(Val::Int(
                    lv.as_i64()?.checked_mul(rv.as_i64()?).ok_or("overflow")?,
                )),
                BinOp::Div => {
                    let b = rv.as_i64()?;
                    if b == 0 {
                        return Err("division by zero");
                    }
                    Ok(Val::Int(lv.as_i64()?.checked_div(b).ok_or("overflow")?))
                }
                BinOp::Mod => {
                    let b = rv.as_i64()?;
                    if b == 0 {
                        return Err("modulo by zero");
                    }
                    Ok(Val::Int(lv.as_i64()?.checked_rem(b).ok_or("overflow")?))
                }
                BinOp::BitAnd => Ok(Val::Int(lv.as_i64()? & rv.as_i64()?)),
                BinOp::BitOr => Ok(Val::Int(lv.as_i64()? | rv.as_i64()?)),
                BinOp::BitXor => Ok(Val::Int(lv.as_i64()? ^ rv.as_i64()?)),
                BinOp::Shl => {
                    let sh = rv.as_i64()?;
                    if !(0..=63).contains(&sh) {
                        return Err("shift count out of 0..=63 range");
                    }
                    Ok(Val::Int(lv.as_i64()?.wrapping_shl(sh as u32)))
                }
                BinOp::Shr => {
                    let sh = rv.as_i64()?;
                    if !(0..=63).contains(&sh) {
                        return Err("shift count out of 0..=63 range");
                    }
                    Ok(Val::Int(lv.as_i64()?.wrapping_shr(sh as u32)))
                }
                BinOp::Eq => Ok(Val::Bool(lv == rv)),
                BinOp::Ne => Ok(Val::Bool(lv != rv)),
                BinOp::Lt => Ok(Val::Bool(lv.as_i64()? < rv.as_i64()?)),
                BinOp::Le => Ok(Val::Bool(lv.as_i64()? <= rv.as_i64()?)),
                BinOp::Gt => Ok(Val::Bool(lv.as_i64()? > rv.as_i64()?)),
                BinOp::Ge => Ok(Val::Bool(lv.as_i64()? >= rv.as_i64()?)),
                BinOp::And | BinOp::Or => unreachable!(),
            }
        }
        Expr::Call {
            namespace,
            func,
            args,
        } => {
            let mut vals = Vec::with_capacity(args.len());
            for a in args {
                vals.push(eval_expr(a, env, cancel)?);
            }
            if namespace.is_none() {
                if func == "import" {
                    let fname = vals
                        .first()
                        .ok_or("usage: import(\"driver.moly\")")?
                        .as_str()?;
                    if env.import_depth >= MAX_IMPORT_DEPTH {
                        return Err("maximum import nesting depth (4) exceeded");
                    }
                    let (entry, src) = fs::read_text(fname)?;
                    if entry.is_binary() {
                        return Err("cannot import binary file");
                    }
                    let tokens = crate::repl::lexer::tokenize(&src).map_err(|e| {
                        println!("\x1b[31m[syntax '{}']\x1b[0m {}", fname, e);
                        e.msg
                    })?;
                    let stmts = crate::repl::parser::parse(&tokens).map_err(|e| {
                        println!("\x1b[31m[parse '{}']\x1b[0m {}", fname, e);
                        e.msg
                    })?;
                    env.import_depth += 1;
                    let res = eval_stmts(&stmts, env, cancel);
                    env.import_depth -= 1;
                    return res;
                }
                if let Some(fdef) = env.funcs.get(func).cloned() {
                    if env.call_depth >= MAX_CALL_DEPTH {
                        return Err("maximum function recursion depth (16) exceeded");
                    }
                    if vals.len() != fdef.params.len() {
                        return Err("wrong number of arguments in function call");
                    }
                    let mut local = Env {
                        vars: BTreeMap::new(),
                        funcs: env.funcs.clone(),
                        call_depth: env.call_depth + 1,
                        import_depth: env.import_depth,
                    };
                    for (p, v) in fdef.params.iter().zip(vals.into_iter()) {
                        local.vars.insert(p.clone(), v);
                    }
                    return eval_stmts(&fdef.body, &mut local, cancel);
                }
            }
            call_builtin(namespace.as_deref(), func.as_str(), &vals, cancel)
        }
    }
}

fn arg_u8(args: &[Val], idx: usize, msg: &'static str) -> Result<u8, &'static str> {
    let n = args.get(idx).ok_or(msg)?.as_i64()?;
    u8::try_from(n).map_err(|_| "pin number out of 0..255 range")
}

fn call_builtin(
    ns: Option<&str>,
    func: &str,
    args: &[Val],
    cancel: Option<&AtomicBool>,
) -> Result<Val, &'static str> {
    match (ns, func) {
        // --- Top-level convenience ---
        (None, "print") | (None, "println") | (None, "put") => {
            for (i, v) in args.iter().enumerate() {
                if i > 0 {
                    print!(" ");
                }
                match v {
                    Val::Str(s) => print!("{}", s),
                    other => print!("{}", other),
                }
            }
            println!();
            Ok(Val::Unit)
        }
        (None, "str") => {
            let v = args.first().ok_or("usage: str(value)")?;
            let s = match v {
                Val::Str(s) => s.clone(),
                Val::Int(n) => format!("{}", n),
                Val::Bool(b) => format!("{}", b),
                Val::Unit => String::new(),
            };
            Ok(Val::Str(s))
        }
        (None, "len") => {
            let s = args.first().ok_or("usage: len(\"text\")")?.as_str()?;
            Ok(Val::Int(s.len() as i64))
        }
        (None, "sleep") | (Some("time"), "sleep") => {
            let ms = args
                .first()
                .ok_or("usage: time::sleep(ms)")?
                .as_i64()?
                .max(0) as u64;
            if let Some(flag) = cancel {
                if time::sleep_ms_cancelable(ms, flag) {
                    return Err("interrupted (Ctrl+C)");
                }
            } else if time::sleep_ms_or_cancelled(ms) {
                return Err("task cancelled");
            }
            Ok(Val::Unit)
        }
        (Some("time"), "now_ms") => Ok(Val::Int(time::now_ms() as i64)),
        (Some("time"), "now_us") => Ok(Val::Int(time::now_us() as i64)),
        (Some("time"), "epoch") => Ok(Val::Int(time::epoch_s() as i64)),
        (Some("time"), "epoch_ms") => Ok(Val::Int(time::epoch_ms() as i64)),
        (Some("time"), "sync") => {
            let server = args.first().map(|v| v.as_str()).transpose()?.unwrap_or("pool.ntp.org");
            let sec = net::ntp_sync(server, 6_000)?;
            Ok(Val::Int(sec as i64))
        }

        // --- GPIO hardware primitives ---
        (Some("gpio"), "mode") => {
            let pin = arg_u8(args, 0, "usage: gpio::mode(pin, out|in|pu|pd)")?;
            let mode_str = args
                .get(1)
                .ok_or("usage: gpio::mode(pin, out|in|pu|pd)")?
                .as_str()?;
            let mode = match mode_str {
                "out" | "output" => GpioMode::Output,
                "in" | "input" => GpioMode::Input,
                "pu" | "pullup" => GpioMode::InputPullUp,
                "pd" | "pulldown" => GpioMode::InputPullDown,
                _ => return Err("invalid GPIO mode (use out, in, pu, pd)"),
            };
            gpio::set_mode(pin, mode)?;
            Ok(Val::Unit)
        }
        (Some("gpio"), "set") => {
            let pin = arg_u8(args, 0, "usage: gpio::set(pin, 0|1)")?;
            let high = args
                .get(1)
                .ok_or("usage: gpio::set(pin, 0|1)")?
                .as_bool()?;
            gpio::write(pin, high)?;
            Ok(Val::Unit)
        }
        (Some("gpio"), "get") => {
            let pin = arg_u8(args, 0, "usage: gpio::get(pin)")?;
            let lvl = gpio::read(pin)?;
            Ok(Val::Int(if lvl { 1 } else { 0 }))
        }
        (Some("gpio"), "toggle") => {
            let pin = arg_u8(args, 0, "usage: gpio::toggle(pin)")?;
            let lvl = gpio::toggle(pin)?;
            Ok(Val::Int(if lvl { 1 } else { 0 }))
        }
        (Some("gpio"), "status") => {
            crate::shell::commands::dispatch("gpio status");
            Ok(Val::Unit)
        }
        (Some("gpio"), "irq_on") => {
            let pin = arg_u8(args, 0, "usage: gpio::irq_on(pin, rising|falling|any)")?;
            let edge_str = args
                .get(1)
                .ok_or("usage: gpio::irq_on(pin, rising|falling|any)")?
                .as_str()?;
            let edge = parse_gpio_edge(edge_str)?;
            gpio::set_irq(pin, edge)?;
            Ok(Val::Unit)
        }
        (Some("gpio"), "irq_off") => {
            let pin = arg_u8(args, 0, "usage: gpio::irq_off(pin)")?;
            gpio::set_irq(pin, GpioEdge::Off)?;
            Ok(Val::Unit)
        }
        (Some("gpio"), "irq_count") => {
            let pin = arg_u8(args, 0, "usage: gpio::irq_count(pin)")?;
            Ok(Val::Int(gpio::irq_count(pin) as i64))
        }
        (Some("gpio"), "irq_clear") => {
            let pin = arg_u8(args, 0, "usage: gpio::irq_clear(pin)")?;
            gpio::clear_irq_count(pin);
            Ok(Val::Unit)
        }
        (Some("gpio"), "wait_edge") => {
            let pin = arg_u8(args, 0, "usage: gpio::wait_edge(pin, rising|falling|any[, timeout_ms])")?;
            let edge_str = args
                .get(1)
                .ok_or("usage: gpio::wait_edge(pin, rising|falling|any[, timeout_ms])")?
                .as_str()?;
            let edge = parse_gpio_edge(edge_str)?;
            let timeout_ms = match args.get(2) {
                Some(v) => v.as_i64()?.max(0) as u64,
                None => 5000,
            };
            let fired = gpio::wait_edge(pin, edge, timeout_ms, cancel)?;
            Ok(Val::Bool(fired))
        }

        // --- Hardware SPI Master primitives ---
        (Some("spi"), "on") => {
            let sck = arg_u8(args, 0, "usage: spi::on(sck, mosi, miso[, cs[, freq[, mode]]])")?;
            let mosi = arg_u8(args, 1, "usage: spi::on(sck, mosi, miso[, cs[, freq[, mode]]])")?;
            let miso = arg_u8(args, 2, "usage: spi::on(sck, mosi, miso[, cs[, freq[, mode]]])")?;
            let cs = match args.get(3) {
                None => None,
                Some(Val::Int(n)) if *n < 0 => None,
                Some(Val::Str(s)) if s == "-" || s == "none" => None,
                Some(_) => Some(arg_u8(args, 3, "invalid SPI CS pin")?),
            };
            let freq = match args.get(4) {
                Some(v) => u32::try_from(v.as_i64()?).map_err(|_| "invalid SPI freq")?,
                None => 1_000_000,
            };
            let mode = match args.get(5) {
                Some(v) => u8::try_from(v.as_i64()?).map_err(|_| "invalid SPI mode (0..3)")?,
                None => 0,
            };
            let st = spi::on(sck, mosi, miso, cs, freq, mode)?;
            println!(
                "\x1b[32m[spi]\x1b[0m ON  SCK=GPIO{} MOSI=GPIO{} MISO=GPIO{} CS={:?} @ {} Hz (mode {})",
                st.sck_pin, st.mosi_pin, st.miso_pin, st.cs_pin, st.freq_hz, st.mode
            );
            Ok(Val::Unit)
        }
        (Some("spi"), "off") => {
            spi::off();
            println!("\x1b[33m[spi]\x1b[0m OFF");
            Ok(Val::Unit)
        }
        (Some("spi"), "loopback") => {
            let en = args
                .first()
                .ok_or("usage: spi::loopback(true|false)")?
                .as_bool()?;
            spi::set_loopback(en)?;
            Ok(Val::Unit)
        }
        (Some("spi"), "xfer") => {
            let hex = args.first().ok_or("usage: spi::xfer(\"9F 00 00\")")?.as_str()?;
            Ok(Val::Str(spi::transfer_hex(hex)?))
        }
        (Some("spi"), "write") => {
            let hex = args.first().ok_or("usage: spi::write(\"01 02\")")?.as_str()?;
            Ok(Val::Int(spi::write_hex(hex)? as i64))
        }
        (Some("spi"), "status") => {
            crate::shell::commands::dispatch("spi status");
            Ok(Val::Unit)
        }

        // --- Structured JSONL telemetry events (`evt::emit` / `evt::kv`) ---
        (Some("evt"), "emit") => {
            let topic = args.first().ok_or("usage: evt::emit(\"topic\", val)")?.as_str()?;
            let v = args.get(1).ok_or("usage: evt::emit(\"topic\", val)")?;
            let vj = val_to_json(v);
            let line = evt::format_scalar(topic, &vj);
            evt::emit_line(&line);
            Ok(Val::Str(line))
        }
        (Some("evt"), "kv") => {
            if args.len() < 3 || (args.len() - 1) % 2 != 0 {
                return Err("usage: evt::kv(\"topic\", \"k1\", v1[, \"k2\", v2...])");
            }
            let topic = args[0].as_str()?;
            let mut owned: Vec<(String, String)> = Vec::new();
            let mut idx = 1usize;
            while idx + 1 < args.len() {
                let k = String::from(args[idx].as_str()?);
                let vj = val_to_json(&args[idx + 1]);
                owned.push((k, vj));
                idx += 2;
            }
            let refs: Vec<(&str, &str)> = owned
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let line = evt::format_kv(topic, &refs);
            evt::emit_line(&line);
            Ok(Val::Str(line))
        }

        // --- UART1 auxiliary peripheral serial primitives ---
        (Some("uart1"), "on") => {
            let baud = args
                .first()
                .ok_or("usage: uart1::on(baud [, tx_pin, rx_pin])")?
                .as_i64()?;
            let baud_u32 = u32::try_from(baud).map_err(|_| "invalid baud rate")?;
            let tx = if args.len() >= 2 {
                Some(arg_u8(args, 1, "invalid tx pin")?)
            } else {
                None
            };
            let rx = if args.len() >= 3 {
                Some(arg_u8(args, 2, "invalid rx pin")?)
            } else {
                None
            };
            let st = uart1::on(baud_u32, tx, rx)?;
            println!(
                "\x1b[32m[uart1]\x1b[0m ON  baud={} | TX=GPIO{} RX=GPIO{} | loopback={}",
                st.baud, st.tx_pin, st.rx_pin, st.loopback
            );
            Ok(Val::Unit)
        }
        (Some("uart1"), "off") => {
            uart1::off();
            println!("\x1b[33m[uart1]\x1b[0m OFF (clock gated & held in reset)");
            Ok(Val::Unit)
        }
        (Some("uart1"), "loopback") => {
            let en = args
                .first()
                .ok_or("usage: uart1::loopback(true|false)")?
                .as_bool()?;
            uart1::set_loopback(en)?;
            println!("[uart1] Hardware loopback = {}", en);
            Ok(Val::Unit)
        }
        (Some("uart1"), "send") => {
            let s = args.first().ok_or("usage: uart1::send(\"text\")")?.as_str()?;
            let n = uart1::send_str(s)?;
            Ok(Val::Int(n as i64))
        }
        (Some("uart1"), "send_hex") => {
            let s = args
                .first()
                .ok_or("usage: uart1::send_hex(\"AA 55 01\")")?
                .as_str()?;
            let n = uart1::send_hex(s)?;
            Ok(Val::Int(n as i64))
        }
        (Some("uart1"), "recv") => {
            let timeout = match args.first() {
                Some(v) => v.as_i64()?.max(0) as u64,
                None => 200,
            };
            let s = uart1::recv_string(timeout, cancel)?;
            Ok(Val::Str(s))
        }
        (Some("uart1"), "recv_hex") => {
            let timeout = match args.first() {
                Some(v) => v.as_i64()?.max(0) as u64,
                None => 200,
            };
            let s = uart1::recv_hex(timeout, cancel)?;
            Ok(Val::Str(s))
        }
        (Some("uart1"), "status") => {
            let st = uart1::status();
            println!(
                "[uart1] state={} | baud={} | TX=GPIO{} RX=GPIO{} | loopback={}",
                if st.enabled { "ON" } else { "OFF" },
                st.baud,
                st.tx_pin,
                st.rx_pin,
                st.loopback
            );
            Ok(Val::Unit)
        }

        // --- Hardware PWM & Servo ---
        (Some("pwm"), "setup") => {
            let ch = arg_u8(args, 0, "usage: pwm::setup(ch, pin, freq_hz)")?;
            let pin = arg_u8(args, 1, "usage: pwm::setup(ch, pin, freq_hz)")?;
            let freq = args
                .get(2)
                .ok_or("usage: pwm::setup(ch, pin, freq_hz)")?
                .as_i64()?;
            let st = pwm::setup(ch, pin, u32::try_from(freq).map_err(|_| "invalid freq")?)?;
            println!("[pwm] CH{} on GPIO{} @ {} Hz", st.channel, st.pin, st.freq_hz);
            Ok(Val::Unit)
        }
        (Some("pwm"), "duty") => {
            let ch = arg_u8(args, 0, "usage: pwm::duty(ch, percent_0_100)")?;
            let pct = arg_u8(args, 1, "usage: pwm::duty(ch, percent_0_100)")?;
            pwm::duty_percent(ch, pct)?;
            Ok(Val::Unit)
        }
        (Some("pwm"), "duty_pm") => {
            let ch = arg_u8(args, 0, "usage: pwm::duty_pm(ch, permille_0_1000)")?;
            let pm = args
                .get(1)
                .ok_or("usage: pwm::duty_pm(ch, permille_0_1000)")?
                .as_i64()?;
            pwm::duty_permille(ch, u16::try_from(pm).map_err(|_| "invalid permille")?)?;
            Ok(Val::Unit)
        }
        (Some("pwm"), "servo") => {
            let ch = arg_u8(args, 0, "usage: pwm::servo(ch, deg_0_180)")?;
            let deg = args
                .get(1)
                .ok_or("usage: pwm::servo(ch, deg_0_180)")?
                .as_i64()?;
            let pm = pwm::servo_angle(ch, u16::try_from(deg).map_err(|_| "invalid angle")?)?;
            Ok(Val::Int(pm as i64))
        }
        (Some("pwm"), "off") => {
            let ch = arg_u8(args, 0, "usage: pwm::off(ch)")?;
            pwm::off(ch)?;
            Ok(Val::Unit)
        }
        (Some("pwm"), "status") => {
            crate::shell::commands::dispatch("pwm status");
            Ok(Val::Unit)
        }

        // --- Hardware I2C0 Master ---
        (Some("i2c"), "on") => {
            let sda = arg_u8(args, 0, "usage: i2c::on(sda, scl [, freq_hz])")?;
            let scl = arg_u8(args, 1, "usage: i2c::on(sda, scl [, freq_hz])")?;
            let freq = match args.get(2) {
                Some(v) => u32::try_from(v.as_i64()?).map_err(|_| "invalid freq")?,
                None => 100_000,
            };
            let st = i2c::on(sda, scl, freq)?;
            println!("[i2c] ON  SDA=GPIO{} SCL=GPIO{} @ {} Hz", st.sda_pin, st.scl_pin, st.freq_hz);
            Ok(Val::Unit)
        }
        (Some("i2c"), "off") => {
            i2c::off();
            println!("[i2c] OFF");
            Ok(Val::Unit)
        }
        (Some("i2c"), "status") => {
            crate::shell::commands::dispatch("i2c status");
            Ok(Val::Unit)
        }
        (Some("i2c"), "scan") => {
            let devs = i2c::scan()?;
            if devs.is_empty() {
                println!("[i2c] Scan (0x08..0x77): 0 devices found");
            } else {
                for addr in &devs {
                    println!("  0x{:02X} ({})", addr, i2c::known_device_hint(*addr));
                }
            }
            Ok(Val::Int(devs.len() as i64))
        }
        (Some("i2c"), "write") => {
            let addr = arg_u8(args, 0, "usage: i2c::write(addr, \"hex\")")?;
            let hex = args.get(1).ok_or("usage: i2c::write(addr, \"hex\")")?.as_str()?;
            let n = i2c::write_hex(addr, hex)?;
            Ok(Val::Int(n as i64))
        }
        (Some("i2c"), "read") => {
            let addr = arg_u8(args, 0, "usage: i2c::read(addr, len)")?;
            let len = args.get(1).ok_or("usage: i2c::read(addr, len)")?.as_i64()?.max(0) as usize;
            Ok(Val::Str(i2c::read_hex(addr, len)?))
        }
        (Some("i2c"), "write_read") => {
            let addr = arg_u8(args, 0, "usage: i2c::write_read(addr, \"tx_hex\", rx_len)")?;
            let hex = args.get(1).ok_or("usage: i2c::write_read(addr, \"tx_hex\", rx_len)")?.as_str()?;
            let len = args.get(2).ok_or("usage: i2c::write_read(addr, \"tx_hex\", rx_len)")?.as_i64()?.max(0) as usize;
            Ok(Val::Str(i2c::write_read_hex(addr, hex, len)?))
        }

        // --- Hardware ADC1 ---
        (Some("adc"), "read_raw") => {
            let pin = arg_u8(args, 0, "usage: adc::read_raw(pin)")?;
            Ok(Val::Int(adc::read_raw(pin)? as i64))
        }
        (Some("adc"), "read_mv") => {
            let pin = arg_u8(args, 0, "usage: adc::read_mv(pin)")?;
            Ok(Val::Int(adc::read_mv(pin)? as i64))
        }

        // --- Blocking Inter-Task IPC Channels ---
        (Some("ipc"), "send") => {
            let topic = args.first().ok_or("usage: ipc::send(\"topic\", value)")?.as_str()?;
            let val = args.get(1).ok_or("usage: ipc::send(\"topic\", value)")?;
            let msg = match val {
                Val::Int(n) => IpcMsg::Int(*n),
                Val::Bool(b) => IpcMsg::Int(if *b { 1 } else { 0 }),
                Val::Str(s) => IpcMsg::Str(s.clone()),
                Val::Unit => IpcMsg::Int(0),
            };
            ipc::send(topic, msg)?;
            Ok(Val::Unit)
        }
        (Some("ipc"), "recv") => {
            let topic = args.first().ok_or("usage: ipc::recv(\"topic\" [, timeout_ms])")?.as_str()?;
            let timeout = match args.get(1) {
                Some(v) => v.as_i64()?.max(0) as u64,
                None => 1000,
            };
            match ipc::recv(topic, timeout, cancel)? {
                Some(IpcMsg::Int(n)) => Ok(Val::Int(n)),
                Some(IpcMsg::Str(s)) => Ok(Val::Str(s)),
                None => Ok(Val::Str(String::new())),
            }
        }
        (Some("ipc"), "status") => {
            crate::shell::commands::dispatch("ipc");
            Ok(Val::Unit)
        }

        // --- Persistent Flash KV Store ---
        (Some("kv"), "set") => {
            let k = args.first().ok_or("usage: kv::set(\"key\", \"val\")")?.as_str()?;
            let v = match args.get(1).ok_or("usage: kv::set(\"key\", \"val\")")? {
                Val::Str(s) => s.clone(),
                Val::Int(n) => format!("{}", n),
                Val::Bool(b) => format!("{}", b),
                Val::Unit => String::new(),
            };
            kv::set(k, &v)?;
            Ok(Val::Unit)
        }
        (Some("kv"), "get") => {
            let k = args.first().ok_or("usage: kv::get(\"key\")")?.as_str()?;
            Ok(Val::Str(kv::get(k).unwrap_or_default()))
        }
        (Some("kv"), "del") => {
            let k = args.first().ok_or("usage: kv::del(\"key\")")?.as_str()?;
            Ok(Val::Bool(kv::del(k)?))
        }
        (Some("kv"), "list") => {
            crate::shell::commands::dispatch("kv list");
            Ok(Val::Unit)
        }
        (Some("kv"), "clear") => {
            kv::clear()?;
            Ok(Val::Unit)
        }

        // --- Hardware RNG / System ---
        (Some("sys"), "rand") => Ok(Val::Int(sys::rand_u32() as i64)),
        (Some("sys"), "rand_range") => {
            let lo = args.first().ok_or("usage: sys::rand_range(min, max)")?.as_i64()?;
            let hi = args.get(1).ok_or("usage: sys::rand_range(min, max)")?.as_i64()?;
            Ok(Val::Int(sys::rand_range(lo, hi)?))
        }

        // --- Hex byte extraction (ideal for I2C / UART sensor frames like DHT20) ---
        (Some("hex"), "byte") => {
            let s = args.first().ok_or("usage: hex::byte(\"18 60 ...\", index)")?.as_str()?;
            let idx = args.get(1).ok_or("usage: hex::byte(\"18 60 ...\", index)")?.as_i64()?;
            if idx < 0 {
                return Err("hex::byte index must be >= 0");
            }
            let bytes = uart1::parse_hex_bytes(s)?;
            let b = *bytes.get(idx as usize).ok_or("hex::byte index out of bounds")?;
            Ok(Val::Int(b as i64))
        }
        (Some("hex"), "len") => {
            let s = args.first().ok_or("usage: hex::len(\"18 60 ...\")")?.as_str()?;
            let bytes = uart1::parse_hex_bytes(s)?;
            Ok(Val::Int(bytes.len() as i64))
        }

        // --- On-chip MolyFS file system (full CRUD + execution) ---
        (Some("fs"), "ls") => {
            crate::shell::commands::dispatch("fs ls");
            Ok(Val::Unit)
        }
        (Some("fs"), "exists") => {
            let name = args.first().ok_or("usage: fs::exists(\"file\")")?.as_str()?;
            Ok(Val::Bool(fs::exists(name)))
        }
        (Some("fs"), "size") => {
            let name = args.first().ok_or("usage: fs::size(\"file\")")?.as_str()?;
            let sz = fs::get_entry(name).map(|e| e.size as i64).unwrap_or(-1);
            Ok(Val::Int(sz))
        }
        (Some("fs"), "read") => {
            let name = args.first().ok_or("usage: fs::read(\"file\")")?.as_str()?;
            let (_, text) = fs::read_text(name)?;
            Ok(Val::Str(text))
        }
        (Some("fs"), "write") => {
            let name = args.first().ok_or("usage: fs::write(\"file\", \"content\")")?.as_str()?;
            let content = match args.get(1).ok_or("usage: fs::write(\"file\", \"content\")")? {
                Val::Str(s) => s.clone(),
                Val::Int(n) => format!("{}", n),
                Val::Bool(b) => format!("{}", b),
                Val::Unit => String::new(),
            };
            // Preserve existing flags (such as AUTORUN) if overwriting an existing file
            let flags = fs::get_entry(name).map(|e| e.flags).unwrap_or(0);
            let e = fs::write(name, content.as_bytes(), flags)?;
            Ok(Val::Int(e.size as i64))
        }
        (Some("fs"), "append") => {
            let name = args.first().ok_or("usage: fs::append(\"file\", \"line\\n\")")?.as_str()?;
            let content = match args.get(1).ok_or("usage: fs::append(\"file\", \"line\\n\")")? {
                Val::Str(s) => s.clone(),
                Val::Int(n) => format!("{}", n),
                Val::Bool(b) => format!("{}", b),
                Val::Unit => String::new(),
            };
            let e = fs::append(name, content.as_bytes())?;
            Ok(Val::Int(e.size as i64))
        }
        (Some("fs"), "mv") => {
            let old = args.first().ok_or("usage: fs::mv(\"old\", \"new\")")?.as_str()?;
            let new = args.get(1).ok_or("usage: fs::mv(\"old\", \"new\")")?.as_str()?;
            fs::rename(old, new)?;
            Ok(Val::Unit)
        }
        (Some("fs"), "cp") => {
            let src = args.first().ok_or("usage: fs::cp(\"src\", \"dst\")")?.as_str()?;
            let dst = args.get(1).ok_or("usage: fs::cp(\"src\", \"dst\")")?.as_str()?;
            let e = fs::copy(src, dst)?;
            Ok(Val::Int(e.size as i64))
        }
        (Some("fs"), "cat") => {
            let name = args.first().ok_or("usage: fs::cat(\"file\")")?.as_str()?;
            let (_, text) = fs::read_text(name)?;
            println!("{}", text);
            Ok(Val::Unit)
        }
        (Some("fs"), "rm") => {
            let name = args.first().ok_or("usage: fs::rm(\"file\")")?.as_str()?;
            fs::delete(name)?;
            Ok(Val::Unit)
        }
        (Some("fs"), "auto") => {
            let name = args.first().ok_or("usage: fs::auto(\"file\", 1|0)")?.as_str()?;
            let en = args.get(1).ok_or("usage: fs::auto(\"file\", 1|0)")?.as_bool()?;
            fs::set_autorun(name, en)?;
            Ok(Val::Unit)
        }
        (Some("fs"), "run") => {
            let name = args.first().ok_or("usage: fs::run(\"file.moly\")")?.as_str()?;
            let id = crate::repl::run_file_bg(name)?;
            Ok(Val::Int(id as i64))
        }
        (Some("fs"), "fetch") => {
            let url = args
                .first()
                .ok_or("usage: fs::fetch(\"http(s)://...\", \"file.moly\")")?
                .as_str()?;
            let name = args
                .get(1)
                .ok_or("usage: fs::fetch(\"http(s)://...\", \"file.moly\")")?
                .as_str()?;
            let e = net::fetch_to_fs(url, name)?;
            Ok(Val::Int(e.size as i64))
        }

        // --- Persistent offline ring-log spool on MolyFS v2 ---
        (Some("logbuf"), "push") => {
            let line = args
                .first()
                .ok_or("usage: logbuf::push(\"line\"[, \"spool.log\", max_bytes])")?
                .as_str()?;
            let name = args
                .get(1)
                .map(|v| v.as_str())
                .transpose()?
                .unwrap_or(crate::logbuf::DEFAULT_SPOOL);
            let max_bytes = args
                .get(2)
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(crate::logbuf::DEFAULT_MAX_BYTES as i64)
                .max(0) as usize;
            let st = crate::logbuf::push(name, line, max_bytes)?;
            Ok(Val::Int(st.lines as i64))
        }
        (Some("logbuf"), "count") => {
            let name = args
                .first()
                .map(|v| v.as_str())
                .transpose()?
                .unwrap_or(crate::logbuf::DEFAULT_SPOOL);
            Ok(Val::Int(crate::logbuf::count(name) as i64))
        }
        (Some("logbuf"), "peek") => {
            let n = args
                .first()
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(1)
                .clamp(0, 64) as usize;
            let name = args
                .get(1)
                .map(|v| v.as_str())
                .transpose()?
                .unwrap_or(crate::logbuf::DEFAULT_SPOOL);
            let lines = crate::logbuf::peek(name, n)?;
            Ok(Val::Str(lines.join("\n")))
        }
        (Some("logbuf"), "pop") => {
            let n = args
                .first()
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(1)
                .clamp(0, 1024) as usize;
            let name = args
                .get(1)
                .map(|v| v.as_str())
                .transpose()?
                .unwrap_or(crate::logbuf::DEFAULT_SPOOL);
            let removed = crate::logbuf::pop(name, n)?;
            Ok(Val::Int(removed as i64))
        }
        (Some("logbuf"), "clear") => {
            let name = args
                .first()
                .map(|v| v.as_str())
                .transpose()?
                .unwrap_or(crate::logbuf::DEFAULT_SPOOL);
            let cleared = crate::logbuf::clear(name)?;
            Ok(Val::Int(cleared as i64))
        }

        // --- MolyLink v1 CRC16 inter-MCU protocol over UART1 ---
        (Some("link"), "on") => {
            let baud = args
                .first()
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(115_200)
                .clamp(1_200, 2_000_000) as u32;
            crate::link::on(baud)?;
            Ok(Val::Str(crate::link::node_id()))
        }
        (Some("link"), "off") => {
            crate::link::off();
            Ok(Val::Unit)
        }
        (Some("link"), "node_id") => Ok(Val::Str(crate::link::node_id())),
        (Some("link"), "serve") => {
            let tid = crate::link::serve_bg()?;
            Ok(Val::Int(tid as i64))
        }
        (Some("link"), "stop") => {
            crate::link::stop_serve();
            Ok(Val::Unit)
        }
        (Some("link"), "ping") => {
            let target = args
                .first()
                .map(|v| v.as_str())
                .transpose()?
                .unwrap_or("*");
            let timeout_ms = args
                .get(1)
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(1500)
                .clamp(200, 15_000) as u64;
            let (f, _rtt) = crate::link::ping(target, timeout_ms, cancel)?;
            Ok(Val::Str(format!("{}:{}", f.topic, f.payload)))
        }
        (Some("link"), "cmd") => {
            let target = args
                .first()
                .ok_or("usage: link::cmd(\"target\", \"command\"[, timeout_ms])")?
                .as_str()?;
            let command = args
                .get(1)
                .ok_or("usage: link::cmd(\"target\", \"command\"[, timeout_ms])")?
                .as_str()?;
            let timeout_ms = args
                .get(2)
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(2000)
                .clamp(300, 15_000) as u64;
            let f = crate::link::send_cmd(target, command, timeout_ms, cancel)?;
            Ok(Val::Str(f.payload))
        }
        (Some("link"), "send") => {
            let topic = args
                .first()
                .ok_or("usage: link::send(\"topic\", \"payload\")")?
                .as_str()?;
            let payload = args
                .get(1)
                .ok_or("usage: link::send(\"topic\", \"payload\")")?
                .as_str()?;
            let seq = crate::link::send_data(topic, payload)?;
            Ok(Val::Int(seq as i64))
        }
        (Some("link"), "telemetry") => {
            let topic = args
                .first()
                .ok_or("usage: link::telemetry(\"src\", \"payload\")")?
                .as_str()?;
            let payload = args
                .get(1)
                .ok_or("usage: link::telemetry(\"src\", \"payload\")")?
                .as_str()?;
            let seq = crate::link::send_telemetry(topic, payload)?;
            Ok(Val::Int(seq as i64))
        }
        (Some("link"), "recv") => {
            let timeout_ms = args
                .first()
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(1000)
                .clamp(0, 30_000) as u64;
            match crate::link::recv_frame(timeout_ms, cancel)? {
                Some(f) => Ok(Val::Str(format!("{}|{}", f.topic, f.payload))),
                None => Ok(Val::Str(String::new())),
            }
        }

        // --- Preemptive task control primitives ---
        (Some("task"), "ps") => {
            crate::shell::commands::dispatch("ps");
            Ok(Val::Unit)
        }
        (Some("task"), "pause") => {
            let id = args.first().ok_or("usage: task::pause(id)")?.as_i64()? as usize;
            task::pause(id)?;
            println!("[task] Paused #{}", id);
            Ok(Val::Unit)
        }
        (Some("task"), "resume") => {
            let id = args.first().ok_or("usage: task::resume(id)")?.as_i64()? as usize;
            task::resume(id)?;
            println!("[task] Resumed #{}", id);
            Ok(Val::Unit)
        }
        (Some("task"), "kill") => {
            let id = args.first().ok_or("usage: task::kill(id)")?.as_i64()? as usize;
            task::kill(id)?;
            println!("[task] Killed #{}", id);
            Ok(Val::Unit)
        }
        (Some("task"), "count") => {
            let n = task::snapshot()
                .iter()
                .filter(|t| t.state != TaskState::Terminated)
                .count();
            Ok(Val::Int(n as i64))
        }

        // --- Native Wireless (Wi-Fi STA / smoltcp TCP-UDP-HTTP / BLE 5.0 Scan) ---
        (Some("wifi"), "on") => {
            let mac = net::wifi_on()?;
            Ok(Val::Str(net::format_mac(mac)))
        }
        (Some("wifi"), "off") => {
            net::wifi_off()?;
            Ok(Val::Unit)
        }
        (Some("wifi"), "scan") => {
            let aps = net::wifi_scan()?;
            crate::shell::commands::print_wifi_aps(&aps);
            Ok(Val::Int(aps.len() as i64))
        }
        (Some("wifi"), "connect") => {
            let (ssid, pass, timeout) = if args.is_empty() {
                let s = kv::get("wifi_ssid")
                    .filter(|v| !v.is_empty())
                    .ok_or("no saved Wi-Fi in KV (save 'wifi_ssid' first or pass ssid, password)")?;
                let p = kv::get("wifi_pass").unwrap_or_default();
                (s, p, 15_000u32)
            } else {
                let s = String::from(args[0].as_str()?);
                let p = String::from(args.get(1).map(|v| v.as_str()).transpose()?.unwrap_or(""));
                let t = args
                    .get(2)
                    .map(|v| v.as_i64())
                    .transpose()?
                    .unwrap_or(15_000)
                    .clamp(3_000, 30_000) as u32;
                (s, p, t)
            };
            let st = net::wifi_connect(&ssid, &pass, timeout)?;
            let ip_str = st.ip.map(net::format_ip).unwrap_or_default();
            Ok(Val::Str(ip_str))
        }
        (Some("wifi"), "ensure") => {
            let retries = args
                .first()
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(3)
                .clamp(1, 5) as u8;
            let st = net::wifi_ensure(retries)?;
            let ip_str = st.ip.map(net::format_ip).unwrap_or_default();
            Ok(Val::Str(ip_str))
        }
        (Some("wifi"), "disconnect") => {
            net::wifi_disconnect()?;
            Ok(Val::Unit)
        }
        (Some("wifi"), "status") => {
            let st = net::wifi_status();
            crate::shell::commands::print_wifi_status(&st);
            Ok(Val::Bool(st.connected))
        }
        (Some("wifi"), "ip") => {
            let st = net::wifi_status();
            Ok(Val::Str(st.ip.map(net::format_ip).unwrap_or_default()))
        }
        (Some("wifi"), "rssi") => {
            let st = net::wifi_status();
            Ok(Val::Int(st.rssi as i64))
        }
        (Some("net"), "udp_send") => {
            let ip = args
                .first()
                .ok_or("usage: net::udp_send(\"ip\", port, \"msg\")")?
                .as_str()?;
            let port_i = args
                .get(1)
                .ok_or("usage: net::udp_send(\"ip\", port, \"msg\")")?
                .as_i64()?;
            let port = u16::try_from(port_i).map_err(|_| "UDP port out of 1..65535 range")?;
            let msg = match args.get(2).ok_or("usage: net::udp_send(\"ip\", port, \"msg\")")? {
                Val::Str(s) => s.clone(),
                Val::Int(n) => format!("{}", n),
                Val::Bool(b) => format!("{}", b),
                Val::Unit => String::new(),
            };
            let n = net::udp_send(ip, port, msg.as_bytes())?;
            Ok(Val::Int(n as i64))
        }
        (Some("net"), "http_get") => {
            let url = args
                .first()
                .ok_or("usage: net::http_get(\"http://...\"[, timeout_ms])")?
                .as_str()?;
            let timeout = args
                .get(1)
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(10_000)
                .clamp(2_000, 30_000) as u32;
            let resp = net::http_get(url, timeout)?;
            LAST_HTTP_STATUS.store(resp.status, Ordering::Relaxed);
            Ok(Val::Str(resp.body))
        }
        (Some("net"), "http_post") => {
            let url = args
                .first()
                .ok_or("usage: net::http_post(\"http://...\", \"body\"[, timeout_ms])")?
                .as_str()?;
            let body = match args
                .get(1)
                .ok_or("usage: net::http_post(\"http://...\", \"body\"[, timeout_ms])")?
            {
                Val::Str(s) => s.clone(),
                Val::Int(n) => format!("{}", n),
                Val::Bool(b) => format!("{}", b),
                Val::Unit => String::new(),
            };
            let timeout = args
                .get(2)
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(10_000)
                .clamp(2_000, 30_000) as u32;
            let resp = net::http_post(url, &body, timeout)?;
            LAST_HTTP_STATUS.store(resp.status, Ordering::Relaxed);
            Ok(Val::Str(resp.body))
        }
        (Some("net"), "http_status") => {
            Ok(Val::Int(LAST_HTTP_STATUS.load(Ordering::Relaxed) as i64))
        }
        (Some("ble"), "scan") => {
            let ms = args
                .first()
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(3000)
                .clamp(500, 15_000) as u32;
            let devs = net::ble_scan(ms)?;
            crate::shell::commands::print_ble_devices(&devs);
            Ok(Val::Int(devs.len() as i64))
        }
        (Some("ble"), "scan_csv") => {
            let ms = args
                .first()
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(3000)
                .clamp(500, 15_000) as u32;
            let devs = net::ble_scan(ms)?;
            let ts = time::epoch_s();
            let mut csv = String::new();
            for d in &devs {
                let mac = net::format_mac(d.addr);
                let name = if d.name.is_empty() { "-" } else { &d.name };
                let clean = name.replace(',', " ");
                csv.push_str(&format!("{},{},{},{}\n", ts, mac, d.rssi, clean));
            }
            Ok(Val::Str(csv))
        }
        (Some("ble"), "adv_start") => {
            let name = args
                .first()
                .ok_or("usage: ble::adv_start(\"MolyBeacon\"[, interval_ms, \"mfg_hex\"])")?
                .as_str()?;
            let interval = args
                .get(1)
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(200)
                .clamp(20, 10_240) as u16;
            let mfg = match args.get(2) {
                Some(v) => uart1::parse_hex_bytes(v.as_str()?)?,
                None => Vec::new(),
            };
            let st = net::ble_adv_start(name, interval, &mfg)?;
            Ok(Val::Str(net::format_mac(st.mac)))
        }
        (Some("ble"), "adv_stop") => {
            net::ble_adv_stop()?;
            Ok(Val::Bool(true))
        }
        (Some("ble"), "adv_active") => Ok(Val::Bool(net::ble_adv_status().active)),

        // --- Hardware Power Management (`HAL v1` PowerOps) ---
        (Some("power"), "status") => {
            let st = sys::power_status()
                .ok_or("Hardware power management unsupported on this board")?;
            println!(
                "[power] CPU={} MHz | Reset={} (0x{:02x}) | LightSleep={}x ({} ms) | DeepSleep={}",
                st.cpu_freq_mhz,
                st.reset_cause,
                st.reset_cause_code,
                st.light_sleep_count,
                st.light_sleep_total_ms,
                if st.deep_sleep_supported { "yes" } else { "no" }
            );
            Ok(Val::Int(st.cpu_freq_mhz as i64))
        }
        (Some("power"), "reset_cause") => {
            let st = sys::power_status()
                .ok_or("Hardware power management unsupported on this board")?;
            Ok(Val::Str(String::from(st.reset_cause)))
        }
        (Some("power"), "sleep") => {
            let ms = args
                .first()
                .ok_or("usage: power::sleep(duration_ms)")?
                .as_i64()?
                .clamp(10, 3_600_000) as u32;
            let elapsed = sys::light_sleep_ms(ms)?;
            Ok(Val::Int(elapsed as i64))
        }
        (Some("power"), "deep") => {
            let ms = args
                .first()
                .ok_or("usage: power::deep(duration_ms)")?
                .as_i64()?
                .clamp(100, 86_400_000) as u32;
            sys::deep_sleep_ms(ms)?;
            Ok(Val::Unit)
        }

        // --- Native MQTT 3.1.1 client ---
        (Some("mqtt"), "connect") => {
            let host = args
                .first()
                .ok_or("usage: mqtt::connect(\"host\"[, port, \"id\", \"user\", \"pass\"])")?
                .as_str()?;
            let port = args
                .get(1)
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(1883);
            let port_u16 = u16::try_from(port).map_err(|_| "MQTT port out of 1..65535")?;
            let cid = args
                .get(2)
                .map(|v| v.as_str())
                .transpose()?
                .unwrap_or("moly-esp32c3");
            let user = args.get(3).map(|v| v.as_str()).transpose()?;
            let pass = args.get(4).map(|v| v.as_str()).transpose()?;
            net::mqtt_connect(host, port_u16, cid, user, pass, 10_000)?;
            Ok(Val::Bool(true))
        }
        (Some("mqtt"), "pub") | (Some("mqtt"), "publish") => {
            let topic = args
                .first()
                .ok_or("usage: mqtt::pub(\"topic\", \"payload\")")?
                .as_str()?;
            let payload = match args.get(1).ok_or("usage: mqtt::pub(\"topic\", \"payload\")")? {
                Val::Str(s) => s.clone(),
                Val::Int(n) => format!("{}", n),
                Val::Bool(b) => format!("{}", b),
                Val::Unit => String::new(),
            };
            net::mqtt_publish(topic, payload.as_bytes(), false)?;
            Ok(Val::Int(payload.len() as i64))
        }
        (Some("mqtt"), "sub") | (Some("mqtt"), "subscribe") => {
            let topic = args
                .first()
                .ok_or("usage: mqtt::sub(\"topic\")")?
                .as_str()?;
            net::mqtt_subscribe(topic)?;
            Ok(Val::Bool(true))
        }
        (Some("mqtt"), "recv") => {
            let timeout = args
                .first()
                .map(|v| v.as_i64())
                .transpose()?
                .unwrap_or(5_000)
                .clamp(0, 60_000) as u32;
            match net::mqtt_recv(timeout)? {
                Some((topic, payload)) => {
                    *LAST_MQTT_TOPIC.lock() = topic;
                    Ok(Val::Str(payload))
                }
                None => {
                    LAST_MQTT_TOPIC.lock().clear();
                    Ok(Val::Str(String::new()))
                }
            }
        }
        (Some("mqtt"), "last_topic") => Ok(Val::Str(LAST_MQTT_TOPIC.lock().clone())),
        (Some("mqtt"), "connected") => Ok(Val::Bool(net::mqtt_status().connected)),
        (Some("mqtt"), "close") => {
            net::mqtt_close()?;
            Ok(Val::Unit)
        }

        // --- Lightweight JSON value extraction ---
        (Some("json"), "get") => {
            let doc = args
                .first()
                .ok_or("usage: json::get(json_str, \"dotted.key\")")?
                .as_str()?;
            let path = args
                .get(1)
                .ok_or("usage: json::get(json_str, \"dotted.key\")")?
                .as_str()?;
            match json::get_path(doc, path)? {
                Some(JsonVal::Int(n)) => Ok(Val::Int(n)),
                Some(JsonVal::Bool(b)) => Ok(Val::Bool(b)),
                Some(JsonVal::Str(s)) => Ok(Val::Str(s)),
                Some(JsonVal::NumStr(s)) => Ok(Val::Str(s)),
                _ => Ok(Val::Unit),
            }
        }
        (Some("json"), "has") => {
            let doc = args
                .first()
                .ok_or("usage: json::has(json_str, \"dotted.key\")")?
                .as_str()?;
            let path = args
                .get(1)
                .ok_or("usage: json::has(json_str, \"dotted.key\")")?
                .as_str()?;
            Ok(Val::Bool(json::has_path(doc, path)?))
        }

        // --- Hardware Watchdog Timer (WDT) ---
        (Some("sys"), "wdt_on") => {
            let ms = args
                .first()
                .ok_or("usage: sys::wdt_on(timeout_ms)")?
                .as_i64()?
                .clamp(1_000, 60_000) as u32;
            let st = sys::wdt_on(ms)?;
            Ok(Val::Int(st.timeout_ms as i64))
        }
        (Some("sys"), "wdt_feed") => {
            sys::wdt_feed();
            Ok(Val::Unit)
        }
        (Some("sys"), "wdt_off") => {
            sys::wdt_off();
            Ok(Val::Unit)
        }

        _ => {
            let _ = format!("{:?}::{}", ns, func);
            Err("unknown function (type 'help' in repl for supported APIs)")
        }
    }
}

fn parse_gpio_edge(s: &str) -> Result<GpioEdge, &'static str> {
    match s {
        "rising" | "rise" | "pos" => Ok(GpioEdge::Rising),
        "falling" | "fall" | "neg" => Ok(GpioEdge::Falling),
        "any" | "both" => Ok(GpioEdge::Any),
        "off" | "none" => Ok(GpioEdge::Off),
        _ => Err("invalid GPIO edge (use rising, falling, any, off)"),
    }
}

static LAST_HTTP_STATUS: AtomicU16 = AtomicU16::new(0);
static LAST_MQTT_TOPIC: IrqSpinLock<String> = IrqSpinLock::new(String::new());

fn val_to_json(v: &Val) -> String {
    match v {
        Val::Int(n) => format!("{}", n),
        Val::Bool(b) => String::from(if *b { "true" } else { "false" }),
        Val::Str(s) => evt::json_string(s),
        Val::Unit => String::from("null"),
    }
}
