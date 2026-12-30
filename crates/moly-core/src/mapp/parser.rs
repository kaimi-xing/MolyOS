//! Zero-dependency `no_std` WebAssembly 1.0 (Wasm32) binary module decoder
//! with one-pass structured control-flow jump table precomputation.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

pub const WASM_MAGIC: [u8; 4] = [0x00, 0x61, 0x73, 0x6D];
pub const WASM_VERSION: [u8; 4] = [0x01, 0x00, 0x00, 0x00];

// Hard parser & instantiation resource ceilings: no untrusted LEB128 count
// from a malformed `.mapp` binary may trigger an unbounded kernel heap allocation.
pub const MAX_WASM_TABLE_LEN: usize = 1024;
const MAX_WASM_TYPES: usize = 256;
const MAX_WASM_PARAMS: usize = 64;
const MAX_WASM_RESULTS: usize = 16;
const MAX_WASM_IMPORTS: usize = 256;
const MAX_WASM_FUNCS: usize = 512;
const MAX_WASM_GLOBALS: usize = 256;
const MAX_WASM_EXPORTS: usize = 256;
const MAX_WASM_ELEMS: usize = 128;
const MAX_WASM_ELEM_ENTRIES: usize = 1024;
const MAX_WASM_LOCAL_GROUPS: usize = 256;
const MAX_WASM_LOCALS: usize = 1024;
const MAX_WASM_DATAS: usize = 256;
const MAX_WASM_NAME_LEN: usize = 128;
const MAX_WASM_BR_TABLE: usize = 512;
const MAX_WASM_BLOCK_DEPTH: usize = 128;

fn try_vec_with_cap<T>(cap: usize, max: usize, err: &'static str) -> Result<Vec<T>, &'static str> {
    if cap > max {
        return Err(err);
    }
    let mut v = Vec::new();
    v.try_reserve_exact(cap)
        .map_err(|_| "wasm parser: out of kernel heap")?;
    Ok(v)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValType {
    I32,
    I64,
    F32,
    F64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WasmVal {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
}

impl WasmVal {
    #[inline]
    pub fn default_for(ty: ValType) -> Self {
        match ty {
            ValType::I32 => Self::I32(0),
            ValType::I64 => Self::I64(0),
            ValType::F32 => Self::F32(0.0),
            ValType::F64 => Self::F64(0.0),
        }
    }

    #[inline]
    pub fn as_i32(self) -> Result<i32, &'static str> {
        match self {
            Self::I32(v) => Ok(v),
            _ => Err("wasm type mismatch: expected i32"),
        }
    }

    #[inline]
    pub fn as_i64(self) -> Result<i64, &'static str> {
        match self {
            Self::I64(v) => Ok(v),
            _ => Err("wasm type mismatch: expected i64"),
        }
    }

    #[inline]
    pub fn as_f32(self) -> Result<f32, &'static str> {
        match self {
            Self::F32(v) => Ok(v),
            _ => Err("wasm type mismatch: expected f32"),
        }
    }

    #[inline]
    pub fn as_f64(self) -> Result<f64, &'static str> {
        match self {
            Self::F64(v) => Ok(v),
            _ => Err("wasm type mismatch: expected f64"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FuncType {
    pub params: Vec<ValType>,
    pub results: Vec<ValType>,
}

#[derive(Debug, Clone)]
pub struct FuncImport {
    pub module: String,
    pub name: String,
    pub type_idx: u32,
}

#[derive(Debug, Clone)]
pub struct GlobalDef {
    pub ty: ValType,
    pub mutable: bool,
    pub init: WasmVal,
}

#[derive(Debug, Clone)]
pub struct ExportDef {
    pub name: String,
    pub kind: u8, // 0=func, 1=table, 2=mem, 3=global
    pub index: u32,
}

#[derive(Debug, Clone)]
pub struct DataSegment {
    pub active_offset: Option<u32>,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct ElemSegment {
    pub offset: u32,
    pub func_indices: Vec<u32>,
}

#[derive(Debug, Clone, Copy)]
pub struct ControlMeta {
    pub else_pc: Option<u32>,
    pub end_pc: u32,
}

#[derive(Debug, Clone)]
pub struct FuncBody {
    pub locals: Vec<ValType>,
    pub code: Vec<u8>,
    /// Precomputed structured branch targets keyed by opcode PC (`block`, `loop`, `if`, `else`).
    pub jumps: BTreeMap<u32, ControlMeta>,
}

#[derive(Debug, Clone)]
pub struct WasmModule {
    pub types: Vec<FuncType>,
    pub imports: Vec<FuncImport>,
    pub func_types: Vec<u32>,
    pub table_min: u32,
    pub mem_min_pages: u32,
    pub mem_max_pages: Option<u32>,
    pub globals: Vec<GlobalDef>,
    pub exports: Vec<ExportDef>,
    pub start_func: Option<u32>,
    pub elems: Vec<ElemSegment>,
    pub codes: Vec<FuncBody>,
    pub datas: Vec<DataSegment>,
}

impl WasmModule {
    pub fn find_export_func(&self, name: &str) -> Option<u32> {
        self.exports
            .iter()
            .find(|e| e.kind == 0 && e.name == name)
            .map(|e| e.index)
    }

    pub fn type_of_func(&self, func_idx: u32) -> Option<&FuncType> {
        let idx = func_idx as usize;
        if idx < self.imports.len() {
            self.types.get(self.imports[idx].type_idx as usize)
        } else {
            let local_idx = idx - self.imports.len();
            let ty_idx = *self.func_types.get(local_idx)?;
            self.types.get(ty_idx as usize)
        }
    }
}

pub struct Reader<'a> {
    data: &'a [u8],
    pub pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    #[inline]
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    #[inline]
    pub fn read_u8(&mut self) -> Result<u8, &'static str> {
        let b = *self.data.get(self.pos).ok_or("unexpected EOF in wasm binary")?;
        self.pos += 1;
        Ok(b)
    }

    pub fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], &'static str> {
        let end = self.pos.checked_add(len).ok_or("wasm slice overflow")?;
        if end > self.data.len() {
            return Err("unexpected EOF in wasm slice");
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    pub fn read_u32_leb(&mut self) -> Result<u32, &'static str> {
        let mut res: u32 = 0;
        let mut shift = 0u32;
        loop {
            let b = self.read_u8()?;
            if shift >= 35 {
                return Err("LEB128 u32 overflow");
            }
            res |= ((b & 0x7F) as u32) << shift;
            if (b & 0x80) == 0 {
                return Ok(res);
            }
            shift += 7;
        }
    }

    pub fn read_i32_leb(&mut self) -> Result<i32, &'static str> {
        let mut res: i32 = 0;
        let mut shift = 0u32;
        loop {
            let b = self.read_u8()?;
            if shift >= 35 {
                return Err("LEB128 i32 overflow");
            }
            res |= ((b & 0x7F) as i32) << shift;
            shift += 7;
            if (b & 0x80) == 0 {
                if shift < 32 && (b & 0x40) != 0 {
                    res |= !0i32 << shift;
                }
                return Ok(res);
            }
        }
    }

    pub fn read_i64_leb(&mut self) -> Result<i64, &'static str> {
        let mut res: i64 = 0;
        let mut shift = 0u32;
        loop {
            let b = self.read_u8()?;
            if shift >= 70 {
                return Err("LEB128 i64 overflow");
            }
            res |= ((b & 0x7F) as i64) << shift;
            shift += 7;
            if (b & 0x80) == 0 {
                if shift < 64 && (b & 0x40) != 0 {
                    res |= !0i64 << shift;
                }
                return Ok(res);
            }
        }
    }

    pub fn read_f32(&mut self) -> Result<f32, &'static str> {
        let b = self.read_bytes(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn read_f64(&mut self) -> Result<f64, &'static str> {
        let b = self.read_bytes(8)?;
        Ok(f64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    pub fn read_name(&mut self) -> Result<String, &'static str> {
        let len = self.read_u32_leb()? as usize;
        if len > MAX_WASM_NAME_LEN {
            return Err("wasm name exceeds 128-byte limit");
        }
        let slice = self.read_bytes(len)?;
        let s = core::str::from_utf8(slice).map_err(|_| "invalid UTF-8 in wasm name")?;
        Ok(String::from(s))
    }

    fn read_valtype(&mut self) -> Result<ValType, &'static str> {
        match self.read_u8()? {
            0x7F => Ok(ValType::I32),
            0x7E => Ok(ValType::I64),
            0x7D => Ok(ValType::F32),
            0x7C => Ok(ValType::F64),
            _ => Err("unsupported wasm value type"),
        }
    }

    fn read_limits(&mut self) -> Result<(u32, Option<u32>), &'static str> {
        let flags = self.read_u8()?;
        let min = self.read_u32_leb()?;
        let max = if (flags & 1) != 0 {
            Some(self.read_u32_leb()?)
        } else {
            None
        };
        Ok((min, max))
    }

    fn read_const_expr(&mut self, globals: &[GlobalDef]) -> Result<WasmVal, &'static str> {
        let op = self.read_u8()?;
        let val = match op {
            0x41 => WasmVal::I32(self.read_i32_leb()?),
            0x42 => WasmVal::I64(self.read_i64_leb()?),
            0x43 => WasmVal::F32(self.read_f32()?),
            0x44 => WasmVal::F64(self.read_f64()?),
            0x23 => {
                let idx = self.read_u32_leb()? as usize;
                globals
                    .get(idx)
                    .ok_or("const expr global index out of bounds")?
                    .init
            }
            _ => return Err("unsupported wasm init const expression"),
        };
        if self.read_u8()? != 0x0B {
            return Err("expected end (0x0B) after const expression");
        }
        Ok(val)
    }
}

/// Decode a standard Wasm 1.0 binary buffer into an executable `WasmModule`.
pub fn parse_module(bytes: &[u8]) -> Result<WasmModule, &'static str> {
    if bytes.len() < 8 || bytes[0..4] != WASM_MAGIC {
        return Err("invalid .mapp binary (missing \\0asm Wasm magic)");
    }
    if bytes[4..8] != WASM_VERSION {
        return Err("unsupported Wasm version (expected v1)");
    }

    let mut r = Reader::new(&bytes[8..]);
    let mut m = WasmModule {
        types: Vec::new(),
        imports: Vec::new(),
        func_types: Vec::new(),
        table_min: 0,
        mem_min_pages: 0,
        mem_max_pages: None,
        globals: Vec::new(),
        exports: Vec::new(),
        start_func: None,
        elems: Vec::new(),
        codes: Vec::new(),
        datas: Vec::new(),
    };

    while r.remaining() > 0 {
        let sec_id = r.read_u8()?;
        let sec_len = r.read_u32_leb()? as usize;
        let sec_bytes = r.read_bytes(sec_len)?;
        let mut sr = Reader::new(sec_bytes);

        match sec_id {
            0 | 12 => {
                // Custom section or DataCount section: safely ignored
            }
            1 => {
                // Type section
                let count = sr.read_u32_leb()? as usize;
                if count > MAX_WASM_TYPES || count > sr.remaining() {
                    return Err("wasm type section count exceeds sandbox limit");
                }
                for _ in 0..count {
                    if sr.read_u8()? != 0x60 {
                        return Err("expected func type marker 0x60");
                    }
                    let n_params = sr.read_u32_leb()? as usize;
                    if n_params > sr.remaining() {
                        return Err("wasm param count exceeds section bytes");
                    }
                    let mut params = try_vec_with_cap(
                        n_params,
                        MAX_WASM_PARAMS,
                        "wasm func param count exceeds sandbox limit",
                    )?;
                    for _ in 0..n_params {
                        params.push(sr.read_valtype()?);
                    }
                    let n_results = sr.read_u32_leb()? as usize;
                    if n_results > sr.remaining() {
                        return Err("wasm result count exceeds section bytes");
                    }
                    let mut results = try_vec_with_cap(
                        n_results,
                        MAX_WASM_RESULTS,
                        "wasm func result count exceeds sandbox limit",
                    )?;
                    for _ in 0..n_results {
                        results.push(sr.read_valtype()?);
                    }
                    m.types.push(FuncType { params, results });
                }
            }
            2 => {
                // Import section (host functions)
                let count = sr.read_u32_leb()? as usize;
                if count > MAX_WASM_IMPORTS || count > sr.remaining() {
                    return Err("wasm import count exceeds sandbox limit");
                }
                for _ in 0..count {
                    let module = sr.read_name()?;
                    let name = sr.read_name()?;
                    let kind = sr.read_u8()?;
                    match kind {
                        0x00 => {
                            let type_idx = sr.read_u32_leb()?;
                            m.imports.push(FuncImport {
                                module,
                                name,
                                type_idx,
                            });
                        }
                        0x01 => {
                            let _reftype = sr.read_u8()?;
                            let (min, _) = sr.read_limits()?;
                            if (min as usize) > MAX_WASM_TABLE_LEN {
                                return Err("wasm imported table size exceeds sandbox limit");
                            }
                            m.table_min = m.table_min.max(min);
                        }
                        0x02 => {
                            let (min, max) = sr.read_limits()?;
                            m.mem_min_pages = min;
                            m.mem_max_pages = max;
                        }
                        0x03 => {
                            let ty = sr.read_valtype()?;
                            let mutable = sr.read_u8()? != 0;
                            if m.globals.len() >= MAX_WASM_GLOBALS {
                                return Err("wasm global count exceeds sandbox limit");
                            }
                            m.globals.push(GlobalDef {
                                ty,
                                mutable,
                                init: WasmVal::default_for(ty),
                            });
                        }
                        _ => return Err("unsupported wasm import kind"),
                    }
                }
            }
            3 => {
                // Function section
                let count = sr.read_u32_leb()? as usize;
                if count > MAX_WASM_FUNCS || count > sr.remaining() {
                    return Err("wasm function count exceeds sandbox limit");
                }
                for _ in 0..count {
                    m.func_types.push(sr.read_u32_leb()?);
                }
            }
            4 => {
                // Table section
                let count = sr.read_u32_leb()? as usize;
                if count > 8 || count > sr.remaining() {
                    return Err("wasm table count exceeds sandbox limit");
                }
                for _ in 0..count {
                    let _reftype = sr.read_u8()?;
                    let (min, _) = sr.read_limits()?;
                    if (min as usize) > MAX_WASM_TABLE_LEN {
                        return Err("wasm table size exceeds sandbox limit");
                    }
                    m.table_min = m.table_min.max(min);
                }
            }
            5 => {
                // Memory section
                let count = sr.read_u32_leb()? as usize;
                if count > 4 || count > sr.remaining() {
                    return Err("wasm memory count exceeds sandbox limit");
                }
                if count > 0 {
                    let (min, max) = sr.read_limits()?;
                    m.mem_min_pages = min;
                    m.mem_max_pages = max;
                }
            }
            6 => {
                // Global section
                let count = sr.read_u32_leb()? as usize;
                if count > MAX_WASM_GLOBALS || count > sr.remaining() {
                    return Err("wasm global count exceeds sandbox limit");
                }
                for _ in 0..count {
                    let ty = sr.read_valtype()?;
                    let mutable = sr.read_u8()? != 0;
                    let init = sr.read_const_expr(&m.globals)?;
                    if m.globals.len() >= MAX_WASM_GLOBALS {
                        return Err("wasm global count exceeds sandbox limit");
                    }
                    m.globals.push(GlobalDef { ty, mutable, init });
                }
            }
            7 => {
                // Export section
                let count = sr.read_u32_leb()? as usize;
                if count > MAX_WASM_EXPORTS || count > sr.remaining() {
                    return Err("wasm export count exceeds sandbox limit");
                }
                for _ in 0..count {
                    let name = sr.read_name()?;
                    let kind = sr.read_u8()?;
                    let index = sr.read_u32_leb()?;
                    m.exports.push(ExportDef { name, kind, index });
                }
            }
            8 => {
                // Start section
                m.start_func = Some(sr.read_u32_leb()?);
            }
            9 => {
                // Element section (supports active funcref table segments for call_indirect)
                let count = sr.read_u32_leb()? as usize;
                if count > MAX_WASM_ELEMS || count > sr.remaining() {
                    return Err("wasm element section count exceeds sandbox limit");
                }
                for _ in 0..count {
                    let flags = sr.read_u32_leb()?;
                    if flags == 0 {
                        let off = sr.read_const_expr(&m.globals)?.as_i32()? as u32;
                        let n = sr.read_u32_leb()? as usize;
                        if n > sr.remaining() {
                            return Err("wasm element entry count exceeds section bytes");
                        }
                        let end = (off as usize)
                            .checked_add(n)
                            .ok_or("wasm element table offset overflow")?;
                        if end > MAX_WASM_TABLE_LEN {
                            return Err("wasm element segment exceeds sandbox table limit");
                        }
                        let mut idxs = try_vec_with_cap(
                            n,
                            MAX_WASM_ELEM_ENTRIES,
                            "wasm element entry count exceeds sandbox limit",
                        )?;
                        for _ in 0..n {
                            idxs.push(sr.read_u32_leb()?);
                        }
                        m.elems.push(ElemSegment {
                            offset: off,
                            func_indices: idxs,
                        });
                    } else {
                        // Skip non-standard passive/declarative element segments cleanly
                        break;
                    }
                }
            }
            10 => {
                // Code section
                let count = sr.read_u32_leb()? as usize;
                if count > MAX_WASM_FUNCS || count > sr.remaining() {
                    return Err("wasm code section count exceeds sandbox limit");
                }
                for _ in 0..count {
                    let body_len = sr.read_u32_leb()? as usize;
                    let body_bytes = sr.read_bytes(body_len)?;
                    let mut br = Reader::new(body_bytes);

                    let local_groups = br.read_u32_leb()? as usize;
                    if local_groups > MAX_WASM_LOCAL_GROUPS || local_groups > br.remaining() {
                        return Err("wasm local group count exceeds sandbox limit");
                    }
                    let mut locals = Vec::new();
                    for _ in 0..local_groups {
                        let n = br.read_u32_leb()? as usize;
                        let ty = br.read_valtype()?;
                        let total = locals
                            .len()
                            .checked_add(n)
                            .ok_or("wasm local count overflow")?;
                        if total > MAX_WASM_LOCALS {
                            return Err("wasm function local count exceeds sandbox limit");
                        }
                        locals
                            .try_reserve(n)
                            .map_err(|_| "wasm parser: out of kernel heap")?;
                        for _ in 0..n {
                            locals.push(ty);
                        }
                    }

                    let code_slice = &body_bytes[br.pos..];
                    let mut code = Vec::new();
                    code.try_reserve_exact(code_slice.len())
                        .map_err(|_| "wasm parser: out of kernel heap")?;
                    code.extend_from_slice(code_slice);
                    let jumps = build_jump_table(&code)?;
                    m.codes.push(FuncBody {
                        locals,
                        code,
                        jumps,
                    });
                }
            }
            11 => {
                // Data section
                let count = sr.read_u32_leb()? as usize;
                if count > MAX_WASM_DATAS || count > sr.remaining() {
                    return Err("wasm data segment count exceeds sandbox limit");
                }
                for _ in 0..count {
                    let flags = sr.read_u32_leb()?;
                    match flags {
                        0 => {
                            let off = sr.read_const_expr(&m.globals)?.as_i32()? as u32;
                            let len = sr.read_u32_leb()? as usize;
                            let slice = sr.read_bytes(len)?;
                            let mut seg = Vec::new();
                            seg.try_reserve_exact(slice.len())
                                .map_err(|_| "wasm parser: out of kernel heap")?;
                            seg.extend_from_slice(slice);
                            m.datas.push(DataSegment {
                                active_offset: Some(off),
                                bytes: seg,
                            });
                        }
                        1 => {
                            let len = sr.read_u32_leb()? as usize;
                            let slice = sr.read_bytes(len)?;
                            let mut seg = Vec::new();
                            seg.try_reserve_exact(slice.len())
                                .map_err(|_| "wasm parser: out of kernel heap")?;
                            seg.extend_from_slice(slice);
                            m.datas.push(DataSegment {
                                active_offset: None,
                                bytes: seg,
                            });
                        }
                        2 => {
                            let _mem_idx = sr.read_u32_leb()?;
                            let off = sr.read_const_expr(&m.globals)?.as_i32()? as u32;
                            let len = sr.read_u32_leb()? as usize;
                            let slice = sr.read_bytes(len)?;
                            let mut seg = Vec::new();
                            seg.try_reserve_exact(slice.len())
                                .map_err(|_| "wasm parser: out of kernel heap")?;
                            seg.extend_from_slice(slice);
                            m.datas.push(DataSegment {
                                active_offset: Some(off),
                                bytes: seg,
                            });
                        }
                        _ => return Err("unsupported wasm data segment flags"),
                    }
                }
            }
            _ => return Err("unknown wasm section id"),
        }
    }

    if m.func_types.len() != m.codes.len() {
        return Err("wasm function/code section count mismatch");
    }

    Ok(m)
}

/// Precompute structured jump targets (`block`/`loop`/`if`/`else` -> `end`) once at load time.
fn build_jump_table(code: &[u8]) -> Result<BTreeMap<u32, ControlMeta>, &'static str> {
    let mut jumps: BTreeMap<u32, ControlMeta> = BTreeMap::new();
    // Stack entries: (start_pc, else_pc_opt)
    let mut stack: Vec<(u32, Option<u32>)> = Vec::new();
    let mut r = Reader::new(code);

    while r.remaining() > 0 {
        let pc = r.pos as u32;
        let op = r.read_u8()?;
        match op {
            0x02 | 0x03 | 0x04 => {
                // block / loop / if: read blocktype (single byte or s33 type index)
                let b = r.read_u8()?;
                if b != 0x40 && b != 0x7F && b != 0x7E && b != 0x7D && b != 0x7C {
                    r.pos -= 1;
                    let _ = r.read_i32_leb()?;
                }
                if stack.len() >= MAX_WASM_BLOCK_DEPTH {
                    return Err("wasm control nesting depth exceeds sandbox limit");
                }
                stack.push((pc, None));
            }
            0x05 => {
                // else
                if let Some(top) = stack.last_mut() {
                    top.1 = Some(pc);
                } else {
                    return Err("unmatched else in wasm bytecode");
                }
            }
            0x0B => {
                // end
                if let Some((start_pc, else_pc)) = stack.pop() {
                    jumps.insert(
                        start_pc,
                        ControlMeta {
                            else_pc,
                            end_pc: pc,
                        },
                    );
                    if let Some(epc) = else_pc {
                        jumps.insert(
                            epc,
                            ControlMeta {
                                else_pc: None,
                                end_pc: pc,
                            },
                        );
                    }
                }
            }
            0x0C | 0x0D | 0x10 | 0x20 | 0x21 | 0x22 | 0x23 | 0x24 => {
                let _ = r.read_u32_leb()?;
            }
            0x0E => {
                // br_table: vec(labelidx) + default labelidx
                let n = r.read_u32_leb()? as usize;
                if n > MAX_WASM_BR_TABLE || n > r.remaining() {
                    return Err("wasm br_table size exceeds sandbox limit");
                }
                for _ in 0..=n {
                    let _ = r.read_u32_leb()?;
                }
            }
            0x11 => {
                // call_indirect: type_idx, table_idx
                let _ = r.read_u32_leb()?;
                let _ = r.read_u32_leb()?;
            }
            0x28..=0x3E => {
                // Memory load/store: align, offset
                let _ = r.read_u32_leb()?;
                let _ = r.read_u32_leb()?;
            }
            0x3F | 0x40 => {
                // memory.size / memory.grow: mem_idx byte
                let _ = r.read_u8()?;
            }
            0x41 => {
                let _ = r.read_i32_leb()?;
            }
            0x42 => {
                let _ = r.read_i64_leb()?;
            }
            0x43 => {
                let _ = r.read_bytes(4)?;
            }
            0x44 => {
                let _ = r.read_bytes(8)?;
            }
            0xFC => {
                // Extended 0xFC prefix (saturating trunc + bulk memory)
                let sub = r.read_u32_leb()?;
                match sub {
                    0..=7 => {}
                    8 => {
                        // memory.init: data_idx, mem_idx
                        let _ = r.read_u32_leb()?;
                        let _ = r.read_u8()?;
                    }
                    9 => {
                        // data.drop: data_idx
                        let _ = r.read_u32_leb()?;
                    }
                    10 => {
                        // memory.copy: dst_mem, src_mem
                        let _ = r.read_u8()?;
                        let _ = r.read_u8()?;
                    }
                    11 => {
                        // memory.fill: mem_idx
                        let _ = r.read_u8()?;
                    }
                    _ => return Err("unsupported wasm 0xFC sub-opcode"),
                }
            }
            _ => {}
        }
    }

    if !stack.is_empty() {
        return Err("unclosed block in wasm bytecode");
    }

    Ok(jumps)
}
