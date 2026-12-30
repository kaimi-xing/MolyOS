//! Sandboxed, bounds-checked, cancelable WebAssembly 1.0 (Wasm32) interpreter.
//!
//! Runs compiled standard `no_std` Rust `.mapp` binaries identically across
//! RV32, ARM Cortex-M3, and RV64 with:
//! - Lazy physical RAM growth inside a strict per-app sandbox cap
//! - Strict bounds checks on every load/store (zero chance of corrupting kernel RAM)
//! - Clean trap catching (`unreachable` / Rust `panic!`, integer div-by-zero, OOB)
//! - Sub-millisecond cooperative cancellation (`Ctrl+C` or `kill <id>`) with 0-byte leak

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::mapp::host::invoke_host;
use crate::mapp::parser::{Reader, WasmModule, WasmVal, MAX_WASM_TABLE_LEN};
use crate::task;

const WASM_PAGE_SIZE: usize = 65_536;
/// Bounded call depth keeps recursive interpreter frames safely inside 10-12 KiB
/// MCU task stacks even under register-constrained ARMv6-M Thumb-1 codegen.
const MAX_CALL_DEPTH: usize = 16;
const MAX_VAL_STACK: usize = 512;
const CANCEL_POLL_MASK: u32 = 0xFF; // Poll cancel flag every 256 branch/call steps

#[cfg(target_pointer_width = "64")]
const MAX_SANDBOX_RAM: usize = 128 * 1024;
#[cfg(not(target_pointer_width = "64"))]
const MAX_SANDBOX_RAM: usize = 48 * 1024;

/// Bounds-checked Wasm32 linear memory backed by a lazily grown `Vec<u8>`.
pub struct LinearMemory {
    pages: u32,
    max_pages: Option<u32>,
    buf: Vec<u8>,
}

impl LinearMemory {
    pub fn new(min_pages: u32, max_pages: Option<u32>) -> Result<Self, String> {
        let pages = min_pages.max(1);
        Ok(Self {
            pages,
            max_pages,
            buf: Vec::new(),
        })
    }

    #[inline]
    fn logical_len(&self) -> usize {
        (self.pages as usize).saturating_mul(WASM_PAGE_SIZE)
    }

    fn ensure_range(&mut self, addr: u32, len: u32) -> Result<usize, String> {
        let start = addr as usize;
        let end = start
            .checked_add(len as usize)
            .ok_or_else(|| String::from("sandbox trap: memory address overflow"))?;
        if end > self.logical_len() {
            return Err(format!(
                "sandbox trap: memory access out of bounds (0x{:x}+{} > 0x{:x})",
                start,
                len,
                self.logical_len()
            ));
        }
        if end > MAX_SANDBOX_RAM {
            return Err(format!(
                "sandbox trap: app memory exceeds {} KiB MCU sandbox cap (0x{:x})",
                MAX_SANDBOX_RAM / 1024,
                end
            ));
        }
        if end > self.buf.len() {
            let grow_to = ((end + 1023) & !1023).min(MAX_SANDBOX_RAM);
            let add = grow_to.saturating_sub(self.buf.len());
            self.buf
                .try_reserve(add)
                .map_err(|_| String::from("sandbox trap: kernel heap exhausted growing linear memory"))?;
            self.buf.resize(grow_to, 0);
        }
        Ok(start)
    }

    pub fn slice(&self, addr: u32, len: u32) -> Result<&[u8], String> {
        let start = addr as usize;
        let end = start
            .checked_add(len as usize)
            .ok_or_else(|| String::from("sandbox trap: memory address overflow"))?;
        if end > self.logical_len() || end > MAX_SANDBOX_RAM {
            return Err(format!(
                "sandbox trap: memory read out of bounds (0x{:x}+{})",
                start, len
            ));
        }
        if end <= self.buf.len() {
            Ok(&self.buf[start..end])
        } else {
            // Reading untouched zero-initialized pages beyond lazy backing: reject only if OOB
            Err(format!(
                "sandbox trap: read into uninitialized lazy region (0x{:x}+{})",
                start, len
            ))
        }
    }

    pub fn read_bytes(&mut self, addr: u32, len: u32) -> Result<&[u8], String> {
        let start = self.ensure_range(addr, len)?;
        Ok(&self.buf[start..start + (len as usize)])
    }

    pub fn write_bytes(&mut self, addr: u32, data: &[u8]) -> Result<(), String> {
        let start = self.ensure_range(addr, data.len() as u32)?;
        self.buf[start..start + data.len()].copy_from_slice(data);
        Ok(())
    }

    pub fn fill(&mut self, addr: u32, val: u8, len: u32) -> Result<(), String> {
        let start = self.ensure_range(addr, len)?;
        self.buf[start..start + (len as usize)].fill(val);
        Ok(())
    }

    pub fn copy_within(&mut self, dst: u32, src: u32, len: u32) -> Result<(), String> {
        if len == 0 {
            return Ok(());
        }
        let s = self.ensure_range(src, len)?;
        let d = self.ensure_range(dst, len)?;
        self.buf.copy_within(s..s + (len as usize), d);
        Ok(())
    }

    pub fn grow(&mut self, delta: u32) -> i32 {
        let Some(next) = self.pages.checked_add(delta) else {
            return -1;
        };
        if let Some(max) = self.max_pages {
            if next > max {
                return -1;
            }
        }
        if (next as usize).saturating_mul(WASM_PAGE_SIZE) > MAX_SANDBOX_RAM {
            return -1;
        }
        let prev = self.pages as i32;
        self.pages = next;
        prev
    }

    #[inline]
    pub fn pages(&self) -> i32 {
        self.pages as i32
    }

    #[inline]
    pub fn physical_bytes(&self) -> usize {
        self.buf.len()
    }
}

#[derive(Clone, Copy)]
enum LabelKind {
    Block,
    Loop,
    If,
}

#[derive(Clone, Copy)]
struct Label {
    kind: LabelKind,
    start_pc: usize,
    end_pc: usize,
    stack_height: usize,
    arity: usize,
}

pub struct WasmVm<'a> {
    module: &'a WasmModule,
    pub mem: LinearMemory,
    globals: Vec<WasmVal>,
    table: Vec<Option<u32>>,
    stack: Vec<WasmVal>,
    steps: u32,
}

impl<'a> WasmVm<'a> {
    pub fn instantiate(module: &'a WasmModule) -> Result<Self, String> {
        let mut mem = LinearMemory::new(module.mem_min_pages, module.mem_max_pages)?;
        for seg in &module.datas {
            if let Some(off) = seg.active_offset {
                if !seg.bytes.is_empty() {
                    mem.write_bytes(off, &seg.bytes)?;
                }
            }
        }

        let globals: Vec<WasmVal> = module.globals.iter().map(|g| g.init).collect();

        let table_min = module.table_min as usize;
        if table_min > MAX_WASM_TABLE_LEN {
            return Err(format!(
                "sandbox trap: table size {} exceeds {} entry cap",
                table_min, MAX_WASM_TABLE_LEN
            ));
        }
        let mut table: Vec<Option<u32>> = Vec::new();
        table
            .try_reserve_exact(table_min)
            .map_err(|_| String::from("sandbox trap: out of kernel heap for table"))?;
        table.resize(table_min, None);
        for elem in &module.elems {
            let end = (elem.offset as usize)
                .checked_add(elem.func_indices.len())
                .ok_or_else(|| String::from("sandbox trap: element table offset overflow"))?;
            if end > MAX_WASM_TABLE_LEN {
                return Err(format!(
                    "sandbox trap: element table end {} exceeds {} entry cap",
                    end, MAX_WASM_TABLE_LEN
                ));
            }
            if end > table.len() {
                table
                    .try_reserve_exact(end - table.len())
                    .map_err(|_| String::from("sandbox trap: out of kernel heap for table"))?;
                table.resize(end, None);
            }
            for (i, &fidx) in elem.func_indices.iter().enumerate() {
                table[(elem.offset as usize) + i] = Some(fidx);
            }
        }

        let mut vm = Self {
            module,
            mem,
            globals,
            table,
            stack: Vec::with_capacity(64),
            steps: 0,
        };

        if let Some(start_fn) = module.start_func {
            let _ = vm.call_func(start_fn, &[], 0, None)?;
        }

        Ok(vm)
    }

    #[inline]
    fn push(&mut self, v: WasmVal) -> Result<(), String> {
        if self.stack.len() >= MAX_VAL_STACK {
            return Err(String::from("sandbox trap: value stack overflow"));
        }
        self.stack.push(v);
        Ok(())
    }

    #[inline]
    fn pop(&mut self) -> Result<WasmVal, String> {
        self.stack
            .pop()
            .ok_or_else(|| String::from("sandbox trap: value stack underflow"))
    }

    #[inline]
    fn pop_i32(&mut self) -> Result<i32, String> {
        self.pop()?.as_i32().map_err(String::from)
    }

    #[inline]
    fn pop_i64(&mut self) -> Result<i64, String> {
        self.pop()?.as_i64().map_err(String::from)
    }

    #[inline]
    fn pop_f32(&mut self) -> Result<f32, String> {
        self.pop()?.as_f32().map_err(String::from)
    }

    #[inline]
    fn pop_f64(&mut self) -> Result<f64, String> {
        self.pop()?.as_f64().map_err(String::from)
    }

    #[inline]
    fn check_cancel(&mut self, cancel: Option<&AtomicBool>) -> Result<(), String> {
        self.steps = self.steps.wrapping_add(1);
        if (self.steps & CANCEL_POLL_MASK) == 0 {
            if task::is_current_cancelled() {
                return Err(String::from("task cancelled"));
            }
            if cancel.is_some_and(|f| f.load(Ordering::Acquire)) {
                return Err(String::from("interrupted (Ctrl+C)"));
            }
        }
        Ok(())
    }

    pub fn call_export(
        &mut self,
        name: &str,
        args: &[WasmVal],
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<WasmVal>, String> {
        let fidx = self
            .module
            .find_export_func(name)
            .ok_or_else(|| format!("exported function '{}' not found in .mapp", name))?;
        self.call_func(fidx, args, 0, cancel)
    }

    fn call_func(
        &mut self,
        func_idx: u32,
        args: &[WasmVal],
        depth: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<WasmVal>, String> {
        if depth >= MAX_CALL_DEPTH {
            return Err(String::from("sandbox trap: call stack overflow"));
        }
        self.check_cancel(cancel)?;

        let idx = func_idx as usize;
        if idx < self.module.imports.len() {
            let imp = &self.module.imports[idx];
            let ret = invoke_host(&imp.module, &imp.name, args, &mut self.mem, cancel)?;
            return Ok(ret.into_iter().collect());
        }

        let local_idx = idx - self.module.imports.len();
        let ty_idx = *self
            .module
            .func_types
            .get(local_idx)
            .ok_or_else(|| String::from("sandbox trap: invalid function index"))?;
        let ftype = self
            .module
            .types
            .get(ty_idx as usize)
            .ok_or_else(|| String::from("sandbox trap: invalid type index"))?;
        let body = self
            .module
            .codes
            .get(local_idx)
            .ok_or_else(|| String::from("sandbox trap: missing function body"))?;

        let mut locals: Vec<WasmVal> = Vec::with_capacity(args.len() + body.locals.len());
        locals.extend_from_slice(args);
        for &lt in &body.locals {
            locals.push(WasmVal::default_for(lt));
        }

        let base_stack = self.stack.len();
        let ret_arity = ftype.results.len();
        let mut labels: Vec<Label> = Vec::new();
        let code = &body.code;
        let mut r = Reader::new(code);

        while r.remaining() > 0 {
            let pc = r.pos;
            let op = r.read_u8().map_err(String::from)?;

            match op {
                // --- Control ---
                0x00 => return Err(String::from("sandbox trap: unreachable (app panic)")),
                0x01 => {} // nop
                0x02 | 0x03 | 0x04 => {
                    let arity = self.read_block_arity(&mut r)?;
                    let meta = *body
                        .jumps
                        .get(&(pc as u32))
                        .ok_or_else(|| String::from("internal: missing jump target"))?;
                    let body_start = r.pos;
                    match op {
                        0x02 => labels.push(Label {
                            kind: LabelKind::Block,
                            start_pc: body_start,
                            end_pc: meta.end_pc as usize,
                            stack_height: self.stack.len(),
                            arity,
                        }),
                        0x03 => labels.push(Label {
                            kind: LabelKind::Loop,
                            start_pc: body_start,
                            end_pc: meta.end_pc as usize,
                            stack_height: self.stack.len(),
                            arity,
                        }),
                        0x04 => {
                            let cond = self.pop_i32()?;
                            if cond != 0 {
                                labels.push(Label {
                                    kind: LabelKind::If,
                                    start_pc: body_start,
                                    end_pc: meta.end_pc as usize,
                                    stack_height: self.stack.len(),
                                    arity,
                                });
                            } else if let Some(epc) = meta.else_pc {
                                labels.push(Label {
                                    kind: LabelKind::If,
                                    start_pc: (epc as usize) + 1,
                                    end_pc: meta.end_pc as usize,
                                    stack_height: self.stack.len(),
                                    arity,
                                });
                                r.pos = (epc as usize) + 1;
                            } else {
                                r.pos = (meta.end_pc as usize) + 1;
                            }
                        }
                        _ => {}
                    }
                }
                0x05 => {
                    // Reached `else` after finishing the `then` branch -> jump to `end`
                    let meta = *body
                        .jumps
                        .get(&(pc as u32))
                        .ok_or_else(|| String::from("internal: missing else target"))?;
                    labels.pop();
                    r.pos = (meta.end_pc as usize) + 1;
                }
                0x0B => {
                    // `end`
                    if labels.pop().is_none() {
                        break; // End of function body
                    }
                }
                0x0C => {
                    let depth_lbl = r.read_u32_leb().map_err(String::from)? as usize;
                    if self.do_branch(&mut labels, depth_lbl, &mut r, base_stack, ret_arity)? {
                        break;
                    }
                    self.check_cancel(cancel)?;
                }
                0x0D => {
                    let depth_lbl = r.read_u32_leb().map_err(String::from)? as usize;
                    let cond = self.pop_i32()?;
                    if cond != 0 {
                        if self.do_branch(&mut labels, depth_lbl, &mut r, base_stack, ret_arity)? {
                            break;
                        }
                        self.check_cancel(cancel)?;
                    }
                }
                0x0E => {
                    let n = r.read_u32_leb().map_err(String::from)? as usize;
                    let mut targets = Vec::with_capacity(n);
                    for _ in 0..n {
                        targets.push(r.read_u32_leb().map_err(String::from)? as usize);
                    }
                    let default_lbl = r.read_u32_leb().map_err(String::from)? as usize;
                    let idx = self.pop_i32()? as u32 as usize;
                    let chosen = targets.get(idx).copied().unwrap_or(default_lbl);
                    if self.do_branch(&mut labels, chosen, &mut r, base_stack, ret_arity)? {
                        break;
                    }
                    self.check_cancel(cancel)?;
                }
                0x0F => break, // return
                0x10 => {
                    let callee = r.read_u32_leb().map_err(String::from)?;
                    let cty = self
                        .module
                        .type_of_func(callee)
                        .ok_or_else(|| String::from("sandbox trap: bad call index"))?;
                    let n_params = cty.params.len();
                    let call_args = self.pop_n(n_params)?;
                    let results = self.call_func(callee, &call_args, depth + 1, cancel)?;
                    for rv in results {
                        self.push(rv)?;
                    }
                }
                0x11 => {
                    let expected_ty = r.read_u32_leb().map_err(String::from)?;
                    let _table_idx = r.read_u32_leb().map_err(String::from)?;
                    let elem_idx = self.pop_i32()? as u32 as usize;
                    let callee = self
                        .table
                        .get(elem_idx)
                        .and_then(|o| *o)
                        .ok_or_else(|| String::from("sandbox trap: undefined indirect call element"))?;
                    let cty = self
                        .module
                        .type_of_func(callee)
                        .ok_or_else(|| String::from("sandbox trap: bad indirect callee"))?;
                    let ety = self
                        .module
                        .types
                        .get(expected_ty as usize)
                        .ok_or_else(|| String::from("sandbox trap: bad indirect type"))?;
                    if cty.params != ety.params || cty.results != ety.results {
                        return Err(String::from("sandbox trap: indirect call signature mismatch"));
                    }
                    let call_args = self.pop_n(cty.params.len())?;
                    let results = self.call_func(callee, &call_args, depth + 1, cancel)?;
                    for rv in results {
                        self.push(rv)?;
                    }
                }

                // --- Parametric ---
                0x1A => {
                    let _ = self.pop()?;
                }
                0x1B => {
                    let c = self.pop_i32()?;
                    let v2 = self.pop()?;
                    let v1 = self.pop()?;
                    self.push(if c != 0 { v1 } else { v2 })?;
                }

                // --- Locals & Globals ---
                0x20 => {
                    let i = r.read_u32_leb().map_err(String::from)? as usize;
                    let v = *locals
                        .get(i)
                        .ok_or_else(|| String::from("sandbox trap: local.get OOB"))?;
                    self.push(v)?;
                }
                0x21 => {
                    let i = r.read_u32_leb().map_err(String::from)? as usize;
                    let v = self.pop()?;
                    *locals
                        .get_mut(i)
                        .ok_or_else(|| String::from("sandbox trap: local.set OOB"))? = v;
                }
                0x22 => {
                    let i = r.read_u32_leb().map_err(String::from)? as usize;
                    let v = *self
                        .stack
                        .last()
                        .ok_or_else(|| String::from("sandbox trap: stack underflow"))?;
                    *locals
                        .get_mut(i)
                        .ok_or_else(|| String::from("sandbox trap: local.tee OOB"))? = v;
                }
                0x23 => {
                    let i = r.read_u32_leb().map_err(String::from)? as usize;
                    let v = *self
                        .globals
                        .get(i)
                        .ok_or_else(|| String::from("sandbox trap: global.get OOB"))?;
                    self.push(v)?;
                }
                0x24 => {
                    let i = r.read_u32_leb().map_err(String::from)? as usize;
                    let v = self.pop()?;
                    *self
                        .globals
                        .get_mut(i)
                        .ok_or_else(|| String::from("sandbox trap: global.set OOB"))? = v;
                }

                // --- Memory Loads ---
                0x28..=0x35 => {
                    let _align = r.read_u32_leb().map_err(String::from)?;
                    let offset = r.read_u32_leb().map_err(String::from)?;
                    let base = self.pop_i32()? as u32;
                    let addr = base
                        .checked_add(offset)
                        .ok_or_else(|| String::from("sandbox trap: memory offset overflow"))?;
                    let val = match op {
                        0x28 => {
                            let b = self.mem.read_bytes(addr, 4)?;
                            WasmVal::I32(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                        }
                        0x29 => {
                            let b = self.mem.read_bytes(addr, 8)?;
                            WasmVal::I64(i64::from_le_bytes([
                                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
                            ]))
                        }
                        0x2A => {
                            let b = self.mem.read_bytes(addr, 4)?;
                            WasmVal::F32(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                        }
                        0x2B => {
                            let b = self.mem.read_bytes(addr, 8)?;
                            WasmVal::F64(f64::from_le_bytes([
                                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
                            ]))
                        }
                        0x2C => WasmVal::I32(self.mem.read_bytes(addr, 1)?[0] as i8 as i32),
                        0x2D => WasmVal::I32(self.mem.read_bytes(addr, 1)?[0] as u8 as i32),
                        0x2E => {
                            let b = self.mem.read_bytes(addr, 2)?;
                            WasmVal::I32(i16::from_le_bytes([b[0], b[1]]) as i32)
                        }
                        0x2F => {
                            let b = self.mem.read_bytes(addr, 2)?;
                            WasmVal::I32(u16::from_le_bytes([b[0], b[1]]) as i32)
                        }
                        0x30 => WasmVal::I64(self.mem.read_bytes(addr, 1)?[0] as i8 as i64),
                        0x31 => WasmVal::I64(self.mem.read_bytes(addr, 1)?[0] as u8 as i64),
                        0x32 => {
                            let b = self.mem.read_bytes(addr, 2)?;
                            WasmVal::I64(i16::from_le_bytes([b[0], b[1]]) as i64)
                        }
                        0x33 => {
                            let b = self.mem.read_bytes(addr, 2)?;
                            WasmVal::I64(u16::from_le_bytes([b[0], b[1]]) as i64)
                        }
                        0x34 => {
                            let b = self.mem.read_bytes(addr, 4)?;
                            WasmVal::I64(i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64)
                        }
                        0x35 => {
                            let b = self.mem.read_bytes(addr, 4)?;
                            WasmVal::I64(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64)
                        }
                        _ => unreachable!(),
                    };
                    self.push(val)?;
                }

                // --- Memory Stores ---
                0x36..=0x3E => {
                    let _align = r.read_u32_leb().map_err(String::from)?;
                    let offset = r.read_u32_leb().map_err(String::from)?;
                    let v = self.pop()?;
                    let base = self.pop_i32()? as u32;
                    let addr = base
                        .checked_add(offset)
                        .ok_or_else(|| String::from("sandbox trap: memory offset overflow"))?;
                    match op {
                        0x36 => self.mem.write_bytes(addr, &v.as_i32().map_err(String::from)?.to_le_bytes())?,
                        0x37 => self.mem.write_bytes(addr, &v.as_i64().map_err(String::from)?.to_le_bytes())?,
                        0x38 => self.mem.write_bytes(addr, &v.as_f32().map_err(String::from)?.to_le_bytes())?,
                        0x39 => self.mem.write_bytes(addr, &v.as_f64().map_err(String::from)?.to_le_bytes())?,
                        0x3A => self.mem.write_bytes(addr, &[v.as_i32().map_err(String::from)? as u8])?,
                        0x3B => self.mem.write_bytes(addr, &(v.as_i32().map_err(String::from)? as u16).to_le_bytes())?,
                        0x3C => self.mem.write_bytes(addr, &[v.as_i64().map_err(String::from)? as u8])?,
                        0x3D => self.mem.write_bytes(addr, &(v.as_i64().map_err(String::from)? as u16).to_le_bytes())?,
                        0x3E => self.mem.write_bytes(addr, &(v.as_i64().map_err(String::from)? as u32).to_le_bytes())?,
                        _ => unreachable!(),
                    }
                }
                0x3F => {
                    let _ = r.read_u8().map_err(String::from)?;
                    self.push(WasmVal::I32(self.mem.pages()))?;
                }
                0x40 => {
                    let _ = r.read_u8().map_err(String::from)?;
                    let delta = self.pop_i32()? as u32;
                    let prev = self.mem.grow(delta);
                    self.push(WasmVal::I32(prev))?;
                }

                // --- Constants ---
                0x41 => {
                    let v = r.read_i32_leb().map_err(String::from)?;
                    self.push(WasmVal::I32(v))?;
                }
                0x42 => {
                    let v = r.read_i64_leb().map_err(String::from)?;
                    self.push(WasmVal::I64(v))?;
                }
                0x43 => {
                    let v = r.read_f32().map_err(String::from)?;
                    self.push(WasmVal::F32(v))?;
                }
                0x44 => {
                    let v = r.read_f64().map_err(String::from)?;
                    self.push(WasmVal::F64(v))?;
                }

                // --- i32 Comparisons ---
                0x45 => { let a = self.pop_i32()?; self.push(WasmVal::I32((a == 0) as i32))?; }
                0x46 => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32((a == b) as i32))?; }
                0x47 => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32((a != b) as i32))?; }
                0x48 => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32((a < b) as i32))?; }
                0x49 => { let b = self.pop_i32()? as u32; let a = self.pop_i32()? as u32; self.push(WasmVal::I32((a < b) as i32))?; }
                0x4A => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32((a > b) as i32))?; }
                0x4B => { let b = self.pop_i32()? as u32; let a = self.pop_i32()? as u32; self.push(WasmVal::I32((a > b) as i32))?; }
                0x4C => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32((a <= b) as i32))?; }
                0x4D => { let b = self.pop_i32()? as u32; let a = self.pop_i32()? as u32; self.push(WasmVal::I32((a <= b) as i32))?; }
                0x4E => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32((a >= b) as i32))?; }
                0x4F => { let b = self.pop_i32()? as u32; let a = self.pop_i32()? as u32; self.push(WasmVal::I32((a >= b) as i32))?; }

                // --- i64 Comparisons ---
                0x50 => { let a = self.pop_i64()?; self.push(WasmVal::I32((a == 0) as i32))?; }
                0x51 => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I32((a == b) as i32))?; }
                0x52 => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I32((a != b) as i32))?; }
                0x53 => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I32((a < b) as i32))?; }
                0x54 => { let b = self.pop_i64()? as u64; let a = self.pop_i64()? as u64; self.push(WasmVal::I32((a < b) as i32))?; }
                0x55 => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I32((a > b) as i32))?; }
                0x56 => { let b = self.pop_i64()? as u64; let a = self.pop_i64()? as u64; self.push(WasmVal::I32((a > b) as i32))?; }
                0x57 => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I32((a <= b) as i32))?; }
                0x58 => { let b = self.pop_i64()? as u64; let a = self.pop_i64()? as u64; self.push(WasmVal::I32((a <= b) as i32))?; }
                0x59 => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I32((a >= b) as i32))?; }
                0x5A => { let b = self.pop_i64()? as u64; let a = self.pop_i64()? as u64; self.push(WasmVal::I32((a >= b) as i32))?; }

                // --- f32 / f64 Comparisons ---
                0x5B => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::I32((a == b) as i32))?; }
                0x5C => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::I32((a != b) as i32))?; }
                0x5D => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::I32((a < b) as i32))?; }
                0x5E => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::I32((a > b) as i32))?; }
                0x5F => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::I32((a <= b) as i32))?; }
                0x60 => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::I32((a >= b) as i32))?; }
                0x61 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::I32((a == b) as i32))?; }
                0x62 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::I32((a != b) as i32))?; }
                0x63 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::I32((a < b) as i32))?; }
                0x64 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::I32((a > b) as i32))?; }
                0x65 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::I32((a <= b) as i32))?; }
                0x66 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::I32((a >= b) as i32))?; }

                // --- i32 Numeric ---
                0x67 => { let a = self.pop_i32()?; self.push(WasmVal::I32(a.leading_zeros() as i32))?; }
                0x68 => { let a = self.pop_i32()?; self.push(WasmVal::I32(a.trailing_zeros() as i32))?; }
                0x69 => { let a = self.pop_i32()?; self.push(WasmVal::I32(a.count_ones() as i32))?; }
                0x6A => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32(a.wrapping_add(b)))?; }
                0x6B => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32(a.wrapping_sub(b)))?; }
                0x6C => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32(a.wrapping_mul(b)))?; }
                0x6D => {
                    let b = self.pop_i32()?;
                    let a = self.pop_i32()?;
                    if b == 0 { return Err(String::from("sandbox trap: i32 division by zero")); }
                    if a == i32::MIN && b == -1 { return Err(String::from("sandbox trap: i32 div overflow")); }
                    self.push(WasmVal::I32(a.wrapping_div(b)))?;
                }
                0x6E => {
                    let b = self.pop_i32()? as u32;
                    let a = self.pop_i32()? as u32;
                    if b == 0 { return Err(String::from("sandbox trap: u32 division by zero")); }
                    self.push(WasmVal::I32((a / b) as i32))?;
                }
                0x6F => {
                    let b = self.pop_i32()?;
                    let a = self.pop_i32()?;
                    if b == 0 { return Err(String::from("sandbox trap: i32 rem by zero")); }
                    let r = if a == i32::MIN && b == -1 { 0 } else { a.wrapping_rem(b) };
                    self.push(WasmVal::I32(r))?;
                }
                0x70 => {
                    let b = self.pop_i32()? as u32;
                    let a = self.pop_i32()? as u32;
                    if b == 0 { return Err(String::from("sandbox trap: u32 rem by zero")); }
                    self.push(WasmVal::I32((a % b) as i32))?;
                }
                0x71 => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32(a & b))?; }
                0x72 => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32(a | b))?; }
                0x73 => { let b = self.pop_i32()?; let a = self.pop_i32()?; self.push(WasmVal::I32(a ^ b))?; }
                0x74 => { let b = self.pop_i32()? as u32; let a = self.pop_i32()?; self.push(WasmVal::I32(a.wrapping_shl(b)))?; }
                0x75 => { let b = self.pop_i32()? as u32; let a = self.pop_i32()?; self.push(WasmVal::I32(a.wrapping_shr(b)))?; }
                0x76 => { let b = self.pop_i32()? as u32; let a = self.pop_i32()? as u32; self.push(WasmVal::I32(a.wrapping_shr(b) as i32))?; }
                0x77 => { let b = self.pop_i32()? as u32; let a = self.pop_i32()? as u32; self.push(WasmVal::I32(a.rotate_left(b) as i32))?; }
                0x78 => { let b = self.pop_i32()? as u32; let a = self.pop_i32()? as u32; self.push(WasmVal::I32(a.rotate_right(b) as i32))?; }

                // --- i64 Numeric ---
                0x79 => { let a = self.pop_i64()?; self.push(WasmVal::I64(a.leading_zeros() as i64))?; }
                0x7A => { let a = self.pop_i64()?; self.push(WasmVal::I64(a.trailing_zeros() as i64))?; }
                0x7B => { let a = self.pop_i64()?; self.push(WasmVal::I64(a.count_ones() as i64))?; }
                0x7C => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I64(a.wrapping_add(b)))?; }
                0x7D => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I64(a.wrapping_sub(b)))?; }
                0x7E => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I64(a.wrapping_mul(b)))?; }
                0x7F => {
                    let b = self.pop_i64()?;
                    let a = self.pop_i64()?;
                    if b == 0 { return Err(String::from("sandbox trap: i64 division by zero")); }
                    if a == i64::MIN && b == -1 { return Err(String::from("sandbox trap: i64 div overflow")); }
                    self.push(WasmVal::I64(a.wrapping_div(b)))?;
                }
                0x80 => {
                    let b = self.pop_i64()? as u64;
                    let a = self.pop_i64()? as u64;
                    if b == 0 { return Err(String::from("sandbox trap: u64 division by zero")); }
                    self.push(WasmVal::I64((a / b) as i64))?;
                }
                0x81 => {
                    let b = self.pop_i64()?;
                    let a = self.pop_i64()?;
                    if b == 0 { return Err(String::from("sandbox trap: i64 rem by zero")); }
                    let r = if a == i64::MIN && b == -1 { 0 } else { a.wrapping_rem(b) };
                    self.push(WasmVal::I64(r))?;
                }
                0x82 => {
                    let b = self.pop_i64()? as u64;
                    let a = self.pop_i64()? as u64;
                    if b == 0 { return Err(String::from("sandbox trap: u64 rem by zero")); }
                    self.push(WasmVal::I64((a % b) as i64))?;
                }
                0x83 => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I64(a & b))?; }
                0x84 => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I64(a | b))?; }
                0x85 => { let b = self.pop_i64()?; let a = self.pop_i64()?; self.push(WasmVal::I64(a ^ b))?; }
                0x86 => { let b = self.pop_i64()? as u32; let a = self.pop_i64()?; self.push(WasmVal::I64(a.wrapping_shl(b)))?; }
                0x87 => { let b = self.pop_i64()? as u32; let a = self.pop_i64()?; self.push(WasmVal::I64(a.wrapping_shr(b)))?; }
                0x88 => { let b = self.pop_i64()? as u32; let a = self.pop_i64()? as u64; self.push(WasmVal::I64(a.wrapping_shr(b) as i64))?; }
                0x89 => { let b = self.pop_i64()? as u32; let a = self.pop_i64()? as u64; self.push(WasmVal::I64(a.rotate_left(b) as i64))?; }
                0x8A => { let b = self.pop_i64()? as u32; let a = self.pop_i64()? as u64; self.push(WasmVal::I64(a.rotate_right(b) as i64))?; }

                // --- f32 / f64 Numeric ---
                0x8B => { let a = self.pop_f32()?; self.push(WasmVal::F32(f32::from_bits(a.to_bits() & 0x7FFF_FFFF)))?; }
                0x8C => { let a = self.pop_f32()?; self.push(WasmVal::F32(-a))?; }
                0x8D => { let a = self.pop_f32()?; self.push(WasmVal::F32(f64_ceil(a as f64) as f32))?; }
                0x8E => { let a = self.pop_f32()?; self.push(WasmVal::F32(f64_floor(a as f64) as f32))?; }
                0x8F => { let a = self.pop_f32()?; self.push(WasmVal::F32(f64_trunc(a as f64) as f32))?; }
                0x90 => { let a = self.pop_f32()?; self.push(WasmVal::F32(f64_nearest(a as f64) as f32))?; }
                0x91 => { let a = self.pop_f32()?; self.push(WasmVal::F32(f64_sqrt(a as f64) as f32))?; }
                0x92 => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::F32(a + b))?; }
                0x93 => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::F32(a - b))?; }
                0x94 => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::F32(a * b))?; }
                0x95 => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::F32(a / b))?; }
                0x96 => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::F32(if a.is_nan() || b.is_nan() { f32::NAN } else if a < b { a } else { b }))?; }
                0x97 => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::F32(if a.is_nan() || b.is_nan() { f32::NAN } else if a > b { a } else { b }))?; }
                0x98 => { let b = self.pop_f32()?; let a = self.pop_f32()?; self.push(WasmVal::F32(f32::from_bits((a.to_bits() & 0x7FFF_FFFF) | (b.to_bits() & 0x8000_0000))))?; }

                0x99 => { let a = self.pop_f64()?; self.push(WasmVal::F64(f64::from_bits(a.to_bits() & 0x7FFF_FFFF_FFFF_FFFF)))?; }
                0x9A => { let a = self.pop_f64()?; self.push(WasmVal::F64(-a))?; }
                0x9B => { let a = self.pop_f64()?; self.push(WasmVal::F64(f64_ceil(a)))?; }
                0x9C => { let a = self.pop_f64()?; self.push(WasmVal::F64(f64_floor(a)))?; }
                0x9D => { let a = self.pop_f64()?; self.push(WasmVal::F64(f64_trunc(a)))?; }
                0x9E => { let a = self.pop_f64()?; self.push(WasmVal::F64(f64_nearest(a)))?; }
                0x9F => { let a = self.pop_f64()?; self.push(WasmVal::F64(f64_sqrt(a)))?; }
                0xA0 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::F64(a + b))?; }
                0xA1 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::F64(a - b))?; }
                0xA2 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::F64(a * b))?; }
                0xA3 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::F64(a / b))?; }
                0xA4 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::F64(if a.is_nan() || b.is_nan() { f64::NAN } else if a < b { a } else { b }))?; }
                0xA5 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::F64(if a.is_nan() || b.is_nan() { f64::NAN } else if a > b { a } else { b }))?; }
                0xA6 => { let b = self.pop_f64()?; let a = self.pop_f64()?; self.push(WasmVal::F64(f64::from_bits((a.to_bits() & 0x7FFF_FFFF_FFFF_FFFF) | (b.to_bits() & 0x8000_0000_0000_0000))))?; }

                // --- Conversions & Sign-Extension ---
                0xA7 => { let a = self.pop_i64()?; self.push(WasmVal::I32(a as i32))?; }
                0xA8 => { let a = self.pop_f32()?; self.push(WasmVal::I32(a as i32))?; }
                0xA9 => { let a = self.pop_f32()?; self.push(WasmVal::I32(a as u32 as i32))?; }
                0xAA => { let a = self.pop_f64()?; self.push(WasmVal::I32(a as i32))?; }
                0xAB => { let a = self.pop_f64()?; self.push(WasmVal::I32(a as u32 as i32))?; }
                0xAC => { let a = self.pop_i32()?; self.push(WasmVal::I64(a as i64))?; }
                0xAD => { let a = self.pop_i32()? as u32; self.push(WasmVal::I64(a as u64 as i64))?; }
                0xAE => { let a = self.pop_f32()?; self.push(WasmVal::I64(a as i64))?; }
                0xAF => { let a = self.pop_f32()?; self.push(WasmVal::I64(a as u64 as i64))?; }
                0xB0 => { let a = self.pop_f64()?; self.push(WasmVal::I64(a as i64))?; }
                0xB1 => { let a = self.pop_f64()?; self.push(WasmVal::I64(a as u64 as i64))?; }
                0xB2 => { let a = self.pop_i32()?; self.push(WasmVal::F32(a as f32))?; }
                0xB3 => { let a = self.pop_i32()? as u32; self.push(WasmVal::F32(a as f32))?; }
                0xB4 => { let a = self.pop_i64()?; self.push(WasmVal::F32(a as f32))?; }
                0xB5 => { let a = self.pop_i64()? as u64; self.push(WasmVal::F32(a as f32))?; }
                0xB6 => { let a = self.pop_f64()?; self.push(WasmVal::F32(a as f32))?; }
                0xB7 => { let a = self.pop_i32()?; self.push(WasmVal::F64(a as f64))?; }
                0xB8 => { let a = self.pop_i32()? as u32; self.push(WasmVal::F64(a as f64))?; }
                0xB9 => { let a = self.pop_i64()?; self.push(WasmVal::F64(a as f64))?; }
                0xBA => { let a = self.pop_i64()? as u64; self.push(WasmVal::F64(a as f64))?; }
                0xBB => { let a = self.pop_f32()?; self.push(WasmVal::F64(a as f64))?; }
                0xBC => { let a = self.pop_f32()?; self.push(WasmVal::I32(a.to_bits() as i32))?; }
                0xBD => { let a = self.pop_f64()?; self.push(WasmVal::I64(a.to_bits() as i64))?; }
                0xBE => { let a = self.pop_i32()?; self.push(WasmVal::F32(f32::from_bits(a as u32)))?; }
                0xBF => { let a = self.pop_i64()?; self.push(WasmVal::F64(f64::from_bits(a as u64)))?; }
                0xC0 => { let a = self.pop_i32()?; self.push(WasmVal::I32(a as i8 as i32))?; }
                0xC1 => { let a = self.pop_i32()?; self.push(WasmVal::I32(a as i16 as i32))?; }
                0xC2 => { let a = self.pop_i64()?; self.push(WasmVal::I64(a as i8 as i64))?; }
                0xC3 => { let a = self.pop_i64()?; self.push(WasmVal::I64(a as i16 as i64))?; }
                0xC4 => { let a = self.pop_i64()?; self.push(WasmVal::I64(a as i32 as i64))?; }

                // --- 0xFC Extended Prefix (Saturating Trunc + Bulk Memory) ---
                0xFC => {
                    let sub = r.read_u32_leb().map_err(String::from)?;
                    match sub {
                        0 => { let a = self.pop_f32()?; self.push(WasmVal::I32(a as i32))?; }
                        1 => { let a = self.pop_f32()?; self.push(WasmVal::I32(a as u32 as i32))?; }
                        2 => { let a = self.pop_f64()?; self.push(WasmVal::I32(a as i32))?; }
                        3 => { let a = self.pop_f64()?; self.push(WasmVal::I32(a as u32 as i32))?; }
                        4 => { let a = self.pop_f32()?; self.push(WasmVal::I64(a as i64))?; }
                        5 => { let a = self.pop_f32()?; self.push(WasmVal::I64(a as u64 as i64))?; }
                        6 => { let a = self.pop_f64()?; self.push(WasmVal::I64(a as i64))?; }
                        7 => { let a = self.pop_f64()?; self.push(WasmVal::I64(a as u64 as i64))?; }
                        8 => {
                            // memory.init
                            let data_idx = r.read_u32_leb().map_err(String::from)? as usize;
                            let _mem_idx = r.read_u8().map_err(String::from)?;
                            let len = self.pop_i32()? as u32 as usize;
                            let src_off = self.pop_i32()? as u32 as usize;
                            let dst = self.pop_i32()? as u32;
                            let seg = self
                                .module
                                .datas
                                .get(data_idx)
                                .ok_or_else(|| String::from("sandbox trap: data segment OOB"))?;
                            let end = src_off
                                .checked_add(len)
                                .ok_or_else(|| String::from("sandbox trap: memory.init overflow"))?;
                            if end > seg.bytes.len() {
                                return Err(String::from("sandbox trap: memory.init OOB"));
                            }
                            self.mem.write_bytes(dst, &seg.bytes[src_off..end])?;
                        }
                        9 => {
                            let _data_idx = r.read_u32_leb().map_err(String::from)?;
                        }
                        10 => {
                            // memory.copy
                            let _dst_mem = r.read_u8().map_err(String::from)?;
                            let _src_mem = r.read_u8().map_err(String::from)?;
                            let len = self.pop_i32()? as u32;
                            let src = self.pop_i32()? as u32;
                            let dst = self.pop_i32()? as u32;
                            self.mem.copy_within(dst, src, len)?;
                        }
                        11 => {
                            // memory.fill
                            let _mem_idx = r.read_u8().map_err(String::from)?;
                            let len = self.pop_i32()? as u32;
                            let val = self.pop_i32()? as u8;
                            let dst = self.pop_i32()? as u32;
                            self.mem.fill(dst, val, len)?;
                        }
                        _ => return Err(format!("sandbox trap: unsupported 0xFC sub-op {}", sub)),
                    }
                }

                other => {
                    return Err(format!(
                        "sandbox trap: unsupported wasm opcode 0x{:02X} @ pc={}",
                        other, pc
                    ));
                }
            }
        }

        // Collect function return values and restore caller stack cleanly
        let results = self.pop_n(ret_arity)?;
        self.stack.truncate(base_stack);
        Ok(results)
    }

    fn read_block_arity(&self, r: &mut Reader<'_>) -> Result<usize, String> {
        let b = r.read_u8().map_err(String::from)?;
        match b {
            0x40 => Ok(0),
            0x7F | 0x7E | 0x7D | 0x7C => Ok(1),
            _ => {
                r.pos -= 1;
                let ty_idx = r.read_i32_leb().map_err(String::from)?;
                let ft = self
                    .module
                    .types
                    .get(ty_idx as usize)
                    .ok_or_else(|| String::from("sandbox trap: invalid block type index"))?;
                Ok(ft.results.len())
            }
        }
    }

    fn pop_n(&mut self, n: usize) -> Result<Vec<WasmVal>, String> {
        if self.stack.len() < n {
            return Err(String::from("sandbox trap: value stack underflow"));
        }
        let split = self.stack.len() - n;
        Ok(self.stack.split_off(split))
    }

    /// Execute structured branch `depth`. Returns `true` if branching out of the function itself.
    fn do_branch(
        &mut self,
        labels: &mut Vec<Label>,
        depth: usize,
        r: &mut Reader<'_>,
        base_stack: usize,
        func_ret_arity: usize,
    ) -> Result<bool, String> {
        if depth == labels.len() {
            // Branching out of function body -> acts as `return`
            let vals = self.pop_n(func_ret_arity)?;
            self.stack.truncate(base_stack);
            self.stack.extend(vals);
            labels.clear();
            return Ok(true);
        }
        if depth > labels.len() {
            return Err(String::from("sandbox trap: branch depth out of range"));
        }

        let target_idx = labels.len() - 1 - depth;
        let target = labels[target_idx];
        match target.kind {
            LabelKind::Loop => {
                // Keep the loop label active and rewind PC to loop body start
                labels.truncate(target_idx + 1);
                self.stack.truncate(target.stack_height);
                r.pos = target.start_pc;
            }
            LabelKind::Block | LabelKind::If => {
                let vals = self.pop_n(target.arity)?;
                labels.truncate(target_idx);
                self.stack.truncate(target.stack_height);
                self.stack.extend(vals);
                r.pos = target.end_pc + 1;
            }
        }
        Ok(false)
    }
}

// --- Pure `no_std` IEEE-754 float math helpers (zero `libm` dependency) ---

fn f64_trunc(x: f64) -> f64 {
    if !x.is_finite() || x.abs() >= 4503599627370496.0 {
        return x;
    }
    (x as i64) as f64
}

fn f64_floor(x: f64) -> f64 {
    let t = f64_trunc(x);
    if x < t { t - 1.0 } else { t }
}

fn f64_ceil(x: f64) -> f64 {
    let t = f64_trunc(x);
    if x > t { t + 1.0 } else { t }
}

fn f64_nearest(x: f64) -> f64 {
    if !x.is_finite() || x.abs() >= 4503599627370496.0 {
        return x;
    }
    let f = f64_floor(x);
    let diff = x - f;
    if diff < 0.5 {
        f
    } else if diff > 0.5 {
        f + 1.0
    } else if ((f as i64) & 1) == 0 {
        f
    } else {
        f + 1.0
    }
}

fn f64_sqrt(x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let mut g = f64::from_bits((x.to_bits() >> 1) + 0x1FF8_0000_0000_0000);
    for _ in 0..8 {
        g = 0.5 * (g + x / g);
    }
    g
}
