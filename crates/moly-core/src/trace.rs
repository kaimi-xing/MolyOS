//! `MolyTrace` — Optional microsecond black-box kernel profiler (`--features trace`).
//!
//! Strictly opt-in via Cargo feature `trace` (disabled by default):
//! - When disabled (`not(feature = "trace")`), every recording hook compiles to an
//!   empty `#[inline(always)]` no-op with **0 bytes Flash, 0 bytes RAM, and 0 us overhead**.
//! - When enabled (`feature = "trace"`), records compact 16-byte microsecond events into
//!   a static 512-entry circular buffer (`8 KiB` `.bss`, zero heap allocations in ISR/trap
//!   paths) covering 1000 Hz tick jitter, preemptive context switches, ISR enter/exit,
//!   Wasm32 `.mapp` start/exit/trap, and `MolyLink` frame TX/RX, and exports standard
//!   Perfetto / Chrome Trace Event JSON (`trace dump`).

#[derive(Debug, Clone, Copy, Default)]
pub struct TraceStats {
    pub enabled: bool,
    pub recording: bool,
    pub capacity: usize,
    pub count: usize,
    pub total_events: u64,
    pub dropped_events: u64,
    pub tick_samples: u64,
    pub min_tick_us: u32,
    pub max_tick_us: u32,
    pub max_jitter_us: u32,
}

#[cfg(feature = "trace")]
mod imp {
    use alloc::vec::Vec;
    use super::TraceStats;
    use crate::hal;
    use crate::sync::IrqSpinLock;
    use crate::{print, println};

    pub const TRACE_CAPACITY: usize = 512;

    pub const KIND_TICK: u8 = 0;
    pub const KIND_SWITCH: u8 = 1;
    pub const KIND_ISR_ENTER: u8 = 2;
    pub const KIND_ISR_EXIT: u8 = 3;
    pub const KIND_MAPP_START: u8 = 4;
    pub const KIND_MAPP_EXIT: u8 = 5;
    pub const KIND_MAPP_TRAP: u8 = 6;
    pub const KIND_LINK_TX: u8 = 7;
    pub const KIND_LINK_RX: u8 = 8;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct TraceEvent {
        pub ts_us: u64,
        pub kind: u8,
        pub arg0: u8,
        pub arg1: u16,
        pub arg2: u32,
    }

    impl TraceEvent {
        const EMPTY: Self = Self {
            ts_us: 0,
            kind: 0,
            arg0: 0,
            arg1: 0,
            arg2: 0,
        };
    }

    struct TraceRing {
        recording: bool,
        head: usize,
        count: usize,
        total_events: u64,
        dropped_events: u64,
        last_tick_us: u64,
        tick_samples: u64,
        min_tick_us: u32,
        max_tick_us: u32,
        max_jitter_us: u32,
        events: [TraceEvent; TRACE_CAPACITY],
    }

    impl TraceRing {
        const fn new() -> Self {
            Self {
                recording: false,
                head: 0,
                count: 0,
                total_events: 0,
                dropped_events: 0,
                last_tick_us: 0,
                tick_samples: 0,
                min_tick_us: u32::MAX,
                max_tick_us: 0,
                max_jitter_us: 0,
                events: [TraceEvent::EMPTY; TRACE_CAPACITY],
            }
        }

        #[inline(always)]
        fn push_raw(&mut self, ev: TraceEvent) {
            self.events[self.head] = ev;
            self.head = (self.head + 1) % TRACE_CAPACITY;
            self.total_events = self.total_events.wrapping_add(1);
            if self.count < TRACE_CAPACITY {
                self.count += 1;
            } else {
                self.dropped_events = self.dropped_events.wrapping_add(1);
            }
        }

        fn reset(&mut self) {
            self.head = 0;
            self.count = 0;
            self.total_events = 0;
            self.dropped_events = 0;
            self.last_tick_us = 0;
            self.tick_samples = 0;
            self.min_tick_us = u32::MAX;
            self.max_tick_us = 0;
            self.max_jitter_us = 0;
        }
    }

    static RING: IrqSpinLock<TraceRing> = IrqSpinLock::new(TraceRing::new());

    #[inline(always)]
    pub fn record_event(kind: u8, arg0: u8, arg1: u16, arg2: u32) {
        let mut r = RING.lock();
        if !r.recording {
            return;
        }
        let ts_us = hal::now_us();
        r.push_raw(TraceEvent {
            ts_us,
            kind,
            arg0,
            arg1,
            arg2,
        });
    }

    #[inline(always)]
    pub fn record_tick(curr_tid: u8, next_tid: u16) {
        let mut r = RING.lock();
        if !r.recording {
            return;
        }
        let ts_us = hal::now_us();
        let dt_us = if r.last_tick_us != 0 && ts_us >= r.last_tick_us {
            let delta = (ts_us - r.last_tick_us).min(u32::MAX as u64) as u32;
            r.tick_samples = r.tick_samples.wrapping_add(1);
            if delta < r.min_tick_us {
                r.min_tick_us = delta;
            }
            if delta > r.max_tick_us {
                r.max_tick_us = delta;
            }
            let jitter = delta.abs_diff(1_000);
            if jitter > r.max_jitter_us {
                r.max_jitter_us = jitter;
            }
            delta
        } else {
            0
        };
        r.last_tick_us = ts_us;
        r.push_raw(TraceEvent {
            ts_us,
            kind: KIND_TICK,
            arg0: curr_tid,
            arg1: next_tid,
            arg2: dt_us,
        });
    }

    pub fn start() {
        let mut r = RING.lock();
        r.reset();
        r.recording = true;
    }

    pub fn stop() {
        RING.lock().recording = false;
    }

    pub fn clear() {
        let mut r = RING.lock();
        let was_rec = r.recording;
        r.reset();
        r.recording = was_rec;
    }

    pub fn status() -> TraceStats {
        let r = RING.lock();
        TraceStats {
            enabled: true,
            recording: r.recording,
            capacity: TRACE_CAPACITY,
            count: r.count,
            total_events: r.total_events,
            dropped_events: r.dropped_events,
            tick_samples: r.tick_samples,
            min_tick_us: if r.tick_samples > 0 { r.min_tick_us } else { 0 },
            max_tick_us: r.max_tick_us,
            max_jitter_us: r.max_jitter_us,
        }
    }

    /// Snapshot and stream the ring buffer as standard Perfetto / Chrome Trace Event JSON.
    pub fn dump_chrome_json() {
        let mut snapshot = Vec::with_capacity(TRACE_CAPACITY);
        let was_recording = {
            let mut r = RING.lock();
            let was = r.recording;
            r.recording = false;
            let cnt = r.count;
            let start = if cnt == TRACE_CAPACITY { r.head } else { 0 };
            for i in 0..cnt {
                snapshot.push(r.events[(start + i) % TRACE_CAPACITY]);
            }
            was
        };
        let count = snapshot.len();

        let b = hal::info();
        println!("MOLY_TRACE_BEGIN");
        print!("{{\"board\":\"{}\",\"arch\":\"{}\",\"tick_hz\":{},\"traceEvents\":[", b.board_name, b.arch_name, b.tick_hz);
        // Track open B-events inside this snapshot window so ring-buffer wraparound
        // never emits orphan Perfetto `E` events without a preceding matching `B`.
        let mut open_mapp: [u8; 32] = [0; 32];
        let mut open_isr: [u8; 32] = [0; 32];
        let mut emitted = 0usize;
        for i in 0..count {
            let e = snapshot[i];
            if emitted > 0 {
                print!(",");
            }
            match e.kind {
                KIND_TICK => {
                    print!(
                        "{{\"name\":\"tick\",\"cat\":\"sched\",\"ph\":\"i\",\"s\":\"g\",\"pid\":1,\"tid\":{},\"ts\":{},\"args\":{{\"next_tid\":{},\"dt_us\":{}}}}}",
                        e.arg0, e.ts_us, e.arg1, e.arg2
                    );
                    emitted += 1;
                }
                KIND_SWITCH => {
                    print!(
                        "{{\"name\":\"ctx_switch\",\"cat\":\"sched\",\"ph\":\"i\",\"s\":\"p\",\"pid\":1,\"tid\":{},\"ts\":{},\"args\":{{\"from\":{},\"to\":{},\"reason\":{}}}}}",
                        e.arg1, e.ts_us, e.arg0, e.arg1, e.arg2
                    );
                    emitted += 1;
                }
                KIND_ISR_ENTER => {
                    let slot = (e.arg0 as usize) & 31;
                    open_isr[slot] = open_isr[slot].saturating_add(1);
                    print!(
                        "{{\"name\":\"isr_{}\",\"cat\":\"irq\",\"ph\":\"B\",\"pid\":1,\"tid\":0,\"ts\":{}}}",
                        e.arg0, e.ts_us
                    );
                    emitted += 1;
                }
                KIND_ISR_EXIT => {
                    let slot = (e.arg0 as usize) & 31;
                    if open_isr[slot] > 0 {
                        open_isr[slot] -= 1;
                        print!(
                            "{{\"name\":\"isr_{}\",\"cat\":\"irq\",\"ph\":\"E\",\"pid\":1,\"tid\":0,\"ts\":{}}}",
                            e.arg0, e.ts_us
                        );
                    } else {
                        print!(
                            "{{\"name\":\"isr_{}\",\"cat\":\"irq\",\"ph\":\"i\",\"s\":\"t\",\"pid\":1,\"tid\":0,\"ts\":{},\"args\":{{\"ring_truncated\":true}}}}",
                            e.arg0, e.ts_us
                        );
                    }
                    emitted += 1;
                }
                KIND_MAPP_START => {
                    let slot = (e.arg0 as usize) & 31;
                    open_mapp[slot] = open_mapp[slot].saturating_add(1);
                    print!(
                        "{{\"name\":\"mapp_run\",\"cat\":\"mapp\",\"ph\":\"B\",\"pid\":1,\"tid\":{},\"ts\":{},\"args\":{{\"bytes\":{}}}}}",
                        e.arg0, e.ts_us, e.arg1
                    );
                    emitted += 1;
                }
                KIND_MAPP_EXIT => {
                    let slot = (e.arg0 as usize) & 31;
                    if open_mapp[slot] > 0 {
                        open_mapp[slot] -= 1;
                        print!(
                            "{{\"name\":\"mapp_run\",\"cat\":\"mapp\",\"ph\":\"E\",\"pid\":1,\"tid\":{},\"ts\":{},\"args\":{{\"exit\":{},\"elapsed_us\":{}}}}}",
                            e.arg0, e.ts_us, e.arg1 as i16, e.arg2
                        );
                    } else {
                        print!(
                            "{{\"name\":\"mapp_exit\",\"cat\":\"mapp\",\"ph\":\"i\",\"s\":\"t\",\"pid\":1,\"tid\":{},\"ts\":{},\"args\":{{\"exit\":{},\"elapsed_us\":{},\"ring_truncated\":true}}}}",
                            e.arg0, e.ts_us, e.arg1 as i16, e.arg2
                        );
                    }
                    emitted += 1;
                }
                KIND_MAPP_TRAP => {
                    let slot = (e.arg0 as usize) & 31;
                    if open_mapp[slot] > 0 {
                        open_mapp[slot] -= 1;
                        // Close the matching `mapp_run` B-span with identical name per Perfetto schema,
                        // followed by an instant marker for the trap event itself.
                        print!(
                            "{{\"name\":\"mapp_run\",\"cat\":\"mapp\",\"ph\":\"E\",\"pid\":1,\"tid\":{},\"ts\":{},\"args\":{{\"trapped\":true,\"elapsed_us\":{}}}}},{{\"name\":\"mapp_trap\",\"cat\":\"mapp\",\"ph\":\"i\",\"s\":\"t\",\"pid\":1,\"tid\":{},\"ts\":{},\"args\":{{\"elapsed_us\":{}}}}}",
                            e.arg0, e.ts_us, e.arg2, e.arg0, e.ts_us, e.arg2
                        );
                    } else {
                        print!(
                            "{{\"name\":\"mapp_trap\",\"cat\":\"mapp\",\"ph\":\"i\",\"s\":\"t\",\"pid\":1,\"tid\":{},\"ts\":{},\"args\":{{\"elapsed_us\":{},\"ring_truncated\":true}}}}",
                            e.arg0, e.ts_us, e.arg2
                        );
                    }
                    emitted += 1;
                }
                KIND_LINK_TX => {
                    print!(
                        "{{\"name\":\"link_tx\",\"cat\":\"link\",\"ph\":\"i\",\"s\":\"t\",\"pid\":1,\"tid\":1,\"ts\":{},\"args\":{{\"kind\":{},\"len\":{},\"seq\":{}}}}}",
                        e.ts_us, e.arg0, e.arg1, e.arg2
                    );
                    emitted += 1;
                }
                KIND_LINK_RX => {
                    print!(
                        "{{\"name\":\"link_rx\",\"cat\":\"link\",\"ph\":\"i\",\"s\":\"t\",\"pid\":1,\"tid\":1,\"ts\":{},\"args\":{{\"kind\":{},\"len\":{},\"seq\":{}}}}}",
                        e.ts_us, e.arg0, e.arg1, e.arg2
                    );
                    emitted += 1;
                }
                _ => {
                    print!(
                        "{{\"name\":\"evt_{}\",\"cat\":\"sys\",\"ph\":\"i\",\"pid\":1,\"tid\":0,\"ts\":{}}}",
                        e.kind, e.ts_us
                    );
                    emitted += 1;
                }
            }
        }
        println!("]}}");
        println!("MOLY_TRACE_END");

        if was_recording {
            RING.lock().recording = true;
        }
    }
}

#[inline(always)]
pub fn is_compiled() -> bool {
    cfg!(feature = "trace")
}

#[inline(always)]
pub fn record_tick(curr_tid: u8, next_tid: u16) {
    #[cfg(feature = "trace")]
    imp::record_tick(curr_tid, next_tid);
    #[cfg(not(feature = "trace"))]
    {
        let _ = (curr_tid, next_tid);
    }
}

#[inline(always)]
pub fn record_switch(prev_tid: u8, next_tid: u16, reason: u8) {
    #[cfg(feature = "trace")]
    imp::record_event(imp::KIND_SWITCH, prev_tid, next_tid, reason as u32);
    #[cfg(not(feature = "trace"))]
    {
        let _ = (prev_tid, next_tid, reason);
    }
}

#[inline(always)]
pub fn record_isr_enter(irq: u8) {
    #[cfg(feature = "trace")]
    imp::record_event(imp::KIND_ISR_ENTER, irq, 0, 0);
    #[cfg(not(feature = "trace"))]
    {
        let _ = irq;
    }
}

#[inline(always)]
pub fn record_isr_exit(irq: u8) {
    #[cfg(feature = "trace")]
    imp::record_event(imp::KIND_ISR_EXIT, irq, 0, 0);
    #[cfg(not(feature = "trace"))]
    {
        let _ = irq;
    }
}

#[inline(always)]
pub fn record_mapp_start(tid: u8, bin_len: usize) {
    #[cfg(feature = "trace")]
    imp::record_event(imp::KIND_MAPP_START, tid, bin_len.min(u16::MAX as usize) as u16, 0);
    #[cfg(not(feature = "trace"))]
    {
        let _ = (tid, bin_len);
    }
}

#[inline(always)]
pub fn record_mapp_exit(tid: u8, code: i32, elapsed_us: u32) {
    #[cfg(feature = "trace")]
    imp::record_event(imp::KIND_MAPP_EXIT, tid, (code as i16) as u16, elapsed_us);
    #[cfg(not(feature = "trace"))]
    {
        let _ = (tid, code, elapsed_us);
    }
}

#[inline(always)]
pub fn record_mapp_trap(tid: u8, elapsed_us: u32) {
    #[cfg(feature = "trace")]
    imp::record_event(imp::KIND_MAPP_TRAP, tid, 0, elapsed_us);
    #[cfg(not(feature = "trace"))]
    {
        let _ = (tid, elapsed_us);
    }
}

#[inline(always)]
pub fn record_link_tx(kind: u8, plen: usize, seq: u8) {
    #[cfg(feature = "trace")]
    imp::record_event(imp::KIND_LINK_TX, kind, plen.min(u16::MAX as usize) as u16, seq as u32);
    #[cfg(not(feature = "trace"))]
    {
        let _ = (kind, plen, seq);
    }
}

#[inline(always)]
pub fn record_link_rx(kind: u8, plen: usize, seq: u8) {
    #[cfg(feature = "trace")]
    imp::record_event(imp::KIND_LINK_RX, kind, plen.min(u16::MAX as usize) as u16, seq as u32);
    #[cfg(not(feature = "trace"))]
    {
        let _ = (kind, plen, seq);
    }
}

pub fn start() {
    #[cfg(feature = "trace")]
    imp::start();
}

pub fn stop() {
    #[cfg(feature = "trace")]
    imp::stop();
}

pub fn clear() {
    #[cfg(feature = "trace")]
    imp::clear();
}

pub fn status() -> TraceStats {
    #[cfg(feature = "trace")]
    {
        imp::status()
    }
    #[cfg(not(feature = "trace"))]
    {
        TraceStats::default()
    }
}

pub fn dump_chrome_json() {
    #[cfg(feature = "trace")]
    imp::dump_chrome_json();
}
