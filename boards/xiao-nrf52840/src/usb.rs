//! Pure `no_std` Rust zero-dependency USB 2.0 Full-Speed CDC-ACM driver for
//! Nordic nRF52840 `USBD` (`0x4002_7000`).
//!
//! Uses strictly 4-byte-aligned static SRAM EasyDMA buffers (`#[repr(C, align(4))]`),
//! implements Nordic Errata 187/171 safely, handles standard USB 2.0 enumeration +
//! CDC-ACM virtual COM port (`EP0` Control, `EP1` Interrupt IN, `EP2` Bulk IN/OUT),
//! and triggers Adafruit UF2 bootloader (`GPREGRET = 0x57`) on 1200-baud touch.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{compiler_fence, Ordering};

const POWER_USBREGSTATUS: usize = 0x4000_0438;

const USBD_BASE: usize = 0x4002_7000;
const TASKS_STARTEPIN0: usize = USBD_BASE + 0x004;
const TASKS_STARTEPIN2: usize = USBD_BASE + 0x00C;
const TASKS_STARTEPOUT0: usize = USBD_BASE + 0x028;
const TASKS_STARTEPOUT2: usize = USBD_BASE + 0x030;
const TASKS_EP0RCVOUT: usize = USBD_BASE + 0x04C;
const TASKS_EP0STATUS: usize = USBD_BASE + 0x050;
const TASKS_EP0STALL: usize = USBD_BASE + 0x054;

const EVENTS_USBRESET: usize = USBD_BASE + 0x100;
const EVENTS_ENDEPIN0: usize = USBD_BASE + 0x108;
const EVENTS_ENDEPIN2: usize = USBD_BASE + 0x110;
const EVENTS_EP0DATADONE: usize = USBD_BASE + 0x128;
const EVENTS_ENDEPOUT0: usize = USBD_BASE + 0x130;
const EVENTS_ENDEPOUT2: usize = USBD_BASE + 0x138;
const EVENTS_USBEVENT: usize = USBD_BASE + 0x158;
const EVENTS_EP0SETUP: usize = USBD_BASE + 0x15C;
const EVENTS_EPDATA: usize = USBD_BASE + 0x160;

const SHORTS: usize = USBD_BASE + 0x200;
const INTENCLR: usize = USBD_BASE + 0x308;
const EVENTCAUSE: usize = USBD_BASE + 0x400;
const EPDATASTATUS: usize = USBD_BASE + 0x46C;

const BMREQUESTTYPE: usize = USBD_BASE + 0x480;
const BREQUEST: usize = USBD_BASE + 0x484;
const WVALUEL: usize = USBD_BASE + 0x488;
const WVALUEH: usize = USBD_BASE + 0x48C;
const WINDEXL: usize = USBD_BASE + 0x490;
const WINDEXH: usize = USBD_BASE + 0x494;
const WLENGTHL: usize = USBD_BASE + 0x498;
const WLENGTHH: usize = USBD_BASE + 0x49C;

const SIZE_EPOUT0: usize = USBD_BASE + 0x4A0;
const SIZE_EPOUT2: usize = USBD_BASE + 0x4A8;

const ENABLE: usize = USBD_BASE + 0x500;
const USBPULLUP: usize = USBD_BASE + 0x504;
const EPINEN: usize = USBD_BASE + 0x510;
const EPOUTEN: usize = USBD_BASE + 0x514;
const LOWPOWER: usize = USBD_BASE + 0x52C;

const EPIN0_PTR: usize = USBD_BASE + 0x600;
const EPIN0_MAXCNT: usize = USBD_BASE + 0x604;
const EPIN2_PTR: usize = USBD_BASE + 0x628;
const EPIN2_MAXCNT: usize = USBD_BASE + 0x62C;

const EPOUT0_PTR: usize = USBD_BASE + 0x700;
const EPOUT0_MAXCNT: usize = USBD_BASE + 0x704;
const EPOUT2_PTR: usize = USBD_BASE + 0x728;
const EPOUT2_MAXCNT: usize = USBD_BASE + 0x72C;

const SHORT_EP0DATADONE_EP0STATUS: u32 = 1 << 2;
const EVENTCAUSE_READY: u32 = 1 << 11;
const EVENTCAUSE_SUSPEND: u32 = 1 << 8;
const EVENTCAUSE_RESUME: u32 = 1 << 9;
const EVENTCAUSE_USBWUALLOWED: u32 = 1 << 10;

// USB 2.00 Device Descriptor (18 bytes, bMaxPacketSize0 = 64, CDC class = 0x02)
static DEVICE_DESC: [u8; 18] = [
    18,         // bLength
    0x01,       // bDescriptorType = DEVICE
    0x00, 0x02, // bcdUSB = 2.00 (no BOS requests!)
    0x02,       // bDeviceClass = CDC
    0x00,       // bDeviceSubClass
    0x00,       // bDeviceProtocol
    64,         // bMaxPacketSize0 = 64 (required by nRF52840 USBD!)
    0xC0, 0x16, // idVendor  = 0x16C0
    0xDD, 0x27, // idProduct = 0x27DD (standard CDC-ACM)
    0x00, 0x01, // bcdDevice = 1.00
    1,          // iManufacturer
    2,          // iProduct
    3,          // iSerialNumber
    1,          // bNumConfigurations
];

// USB 2.00 CDC-ACM Configuration Descriptor (67 bytes total)
static CONFIG_DESC: [u8; 67] = [
    // Configuration Descriptor (9 B)
    9, 0x02, 67, 0, 2, 1, 0, 0x80, 50,
    // Interface 0: CDC Communication Class (9 B)
    9, 0x04, 0, 0, 1, 0x02, 0x02, 0x01, 0,
    // CDC Header Functional Descriptor (5 B)
    5, 0x24, 0x00, 0x10, 0x01,
    // CDC Call Management Functional Descriptor (5 B)
    5, 0x24, 0x01, 0x00, 1,
    // CDC ACM Functional Descriptor (4 B) — supports line coding & control line state
    4, 0x24, 0x02, 0x02,
    // CDC Union Functional Descriptor (5 B) — Master IF 0, Slave IF 1
    5, 0x24, 0x06, 0, 1,
    // Endpoint 0x81 Interrupt IN (7 B, max 8 B, 16 ms)
    7, 0x05, 0x81, 0x03, 8, 0, 16,
    // Interface 1: CDC Data Class (9 B)
    9, 0x04, 1, 0, 2, 0x0A, 0x00, 0x00, 0,
    // Endpoint 0x02 Bulk OUT (7 B, max 64 B)
    7, 0x05, 0x02, 0x02, 64, 0, 0,
    // Endpoint 0x82 Bulk IN (7 B, max 64 B)
    7, 0x05, 0x82, 0x02, 64, 0, 0,
];

#[repr(C, align(4))]
struct AlignedBuf<const N: usize>([u8; N]);

static mut EP0_TX_BUF: AlignedBuf<128> = AlignedBuf([0; 128]);
static mut EP0_RX_BUF: AlignedBuf<64> = AlignedBuf([0; 64]);
static mut EP2_TX_BUF: AlignedBuf<64> = AlignedBuf([0; 64]);
static mut EP2_RX_BUF: AlignedBuf<64> = AlignedBuf([0; 64]);

pub struct NrfUsbCdc {
    pub configured: bool,
    pub dtr: bool,
    pub saw_1200: bool,
    pub reset_count: u32,
    pub setup_count: u32,
    line_coding: [u8; 7],
    ep0_tx_len: usize,
    ep0_tx_pos: usize,
    ep0_tx_wlen: usize,
    ep0_tx_active: bool,
    ep0_need_zlp: bool,
    ep0_rx_active: bool,
    ep2_tx_busy: bool,
}

impl NrfUsbCdc {
    pub const fn new() -> Self {
        Self {
            configured: false,
            dtr: false,
            saw_1200: false,
            reset_count: 0,
            setup_count: 0,
            // Default 115200 8N1 (0x0001C200 LE, 1 stop=0, parity=0, bits=8)
            line_coding: [0x00, 0xC2, 0x01, 0x00, 0x00, 0x00, 0x08],
            ep0_tx_len: 0,
            ep0_tx_pos: 0,
            ep0_tx_wlen: 0,
            ep0_tx_active: false,
            ep0_need_zlp: false,
            ep0_rx_active: false,
            ep2_tx_busy: false,
        }
    }

    pub unsafe fn init(&mut self, delay_us: fn(u64), now_us: fn() -> u64) {
        // 1. Clean detach in case Adafruit UF2 bootloader left USBD enabled
        write_volatile(INTENCLR as *mut u32, 0xFFFF_FFFF);
        write_volatile(USBPULLUP as *mut u32, 0);
        write_volatile(ENABLE as *mut u32, 0);
        write_volatile(EVENTCAUSE as *mut u32, 0xFFFF_FFFF);
        delay_us(20_000);

        // 2. Wait up to 500 ms for VBUS + 3.3V USB regulator ready
        let t0 = now_us();
        while (read_volatile(POWER_USBREGSTATUS as *const u32) & 0x3) != 0x3 {
            if now_us().saturating_sub(t0) > 500_000 {
                break;
            }
        }

        // 3. Official Nordic Errata 187 pre-enable sequence
        write_volatile(0x4006_EC00 as *mut u32, 0x0000_9375);
        write_volatile(0x4006_ED14 as *mut u32, 0x0000_0003);
        write_volatile(0x4006_EC00 as *mut u32, 0x0000_9375);

        write_volatile(EVENTS_USBEVENT as *mut u32, 0);
        write_volatile(EVENTCAUSE as *mut u32, 0xFFFF_FFFF);
        write_volatile(ENABLE as *mut u32, 1);

        let t1 = now_us();
        while (read_volatile(EVENTCAUSE as *const u32) & EVENTCAUSE_READY) == 0 {
            if now_us().saturating_sub(t1) > 200_000 {
                break;
            }
        }
        write_volatile(EVENTCAUSE as *mut u32, EVENTCAUSE_READY);
        write_volatile(EVENTS_USBEVENT as *mut u32, 0);

        // 4. Official Nordic Errata 187 post-enable sequence
        write_volatile(0x4006_EC00 as *mut u32, 0x0000_9375);
        write_volatile(0x4006_ED14 as *mut u32, 0x0000_0000);
        write_volatile(0x4006_EC00 as *mut u32, 0x0000_9375);

        // 5. Clear stale flags & connect D+ pull-up
        write_volatile(EVENTS_USBRESET as *mut u32, 0);
        write_volatile(EVENTS_EP0SETUP as *mut u32, 0);
        write_volatile(EVENTS_EP0DATADONE as *mut u32, 0);
        write_volatile(EVENTS_EPDATA as *mut u32, 0);
        write_volatile(EPDATASTATUS as *mut u32, 0xFFFF_FFFF);
        write_volatile(SHORTS as *mut u32, 0);
        write_volatile(LOWPOWER as *mut u32, 0);
        write_volatile(EPINEN as *mut u32, (1 << 0) | (1 << 1) | (1 << 2));
        write_volatile(EPOUTEN as *mut u32, (1 << 0) | (1 << 2));
        write_volatile(USBPULLUP as *mut u32, 1);
    }

    unsafe fn ep0_start_in(&mut self, data: &[u8], w_length: usize) {
        let len = data.len().min(w_length).min(128);
        let dst = &mut (*core::ptr::addr_of_mut!(EP0_TX_BUF)).0;
        dst[..len].copy_from_slice(&data[..len]);
        self.ep0_tx_len = len;
        self.ep0_tx_pos = 0;
        self.ep0_tx_wlen = w_length;
        self.ep0_tx_active = true;
        self.ep0_need_zlp = len > 0 && (len % 64) == 0 && len < w_length;
        self.ep0_send_next_chunk();
    }

    unsafe fn ep0_send_next_chunk(&mut self) {
        let rem = self.ep0_tx_len.saturating_sub(self.ep0_tx_pos);
        let base = (*core::ptr::addr_of!(EP0_TX_BUF)).0.as_ptr() as usize;
        let (ptr, chunk, is_last) = if rem > 0 {
            let c = rem.min(64);
            let more_data = self.ep0_tx_pos + c < self.ep0_tx_len;
            let last = !more_data && !self.ep0_need_zlp;
            (base + self.ep0_tx_pos, c, last)
        } else if self.ep0_need_zlp {
            self.ep0_need_zlp = false;
            (base, 0usize, true)
        } else {
            self.ep0_tx_active = false;
            return;
        };

        write_volatile(
            SHORTS as *mut u32,
            if is_last { SHORT_EP0DATADONE_EP0STATUS } else { 0 },
        );
        write_volatile(EPIN0_PTR as *mut u32, ptr as u32);
        write_volatile(EPIN0_MAXCNT as *mut u32, chunk as u32);
        write_volatile(EVENTS_ENDEPIN0 as *mut u32, 0);
        write_volatile(EVENTS_EP0DATADONE as *mut u32, 0);
        compiler_fence(Ordering::Release);
        write_volatile(TASKS_STARTEPIN0 as *mut u32, 1);
        let mut spins = 0u32;
        while read_volatile(EVENTS_ENDEPIN0 as *const u32) == 0 && spins < 200_000 {
            spins += 1;
        }
        write_volatile(EVENTS_ENDEPIN0 as *mut u32, 0);
        compiler_fence(Ordering::Acquire);

        self.ep0_tx_pos += chunk;
        if is_last {
            self.ep0_tx_active = false;
        }
    }

    unsafe fn send_string_desc(&mut self, s: &str, w_length: usize) {
        let mut tmp = [0u8; 64];
        let mut pos = 2usize;
        for b in s.bytes() {
            if pos + 2 > tmp.len() {
                break;
            }
            tmp[pos] = b;
            tmp[pos + 1] = 0;
            pos += 2;
        }
        tmp[0] = pos as u8;
        tmp[1] = 0x03; // STRING descriptor
        self.ep0_start_in(&tmp[..pos], w_length);
    }

    unsafe fn handle_setup(&mut self) {
        self.setup_count = self.setup_count.wrapping_add(1);
        self.ep0_tx_active = false;
        self.ep0_rx_active = false;
        write_volatile(SHORTS as *mut u32, 0);
        write_volatile(EVENTS_EP0DATADONE as *mut u32, 0);

        let bm_req = (read_volatile(BMREQUESTTYPE as *const u32) & 0xFF) as u8;
        let b_req = (read_volatile(BREQUEST as *const u32) & 0xFF) as u8;
        let w_val = ((read_volatile(WVALUEH as *const u32) & 0xFF) << 8)
            | (read_volatile(WVALUEL as *const u32) & 0xFF);
        let _w_idx = ((read_volatile(WINDEXH as *const u32) & 0xFF) << 8)
            | (read_volatile(WINDEXL as *const u32) & 0xFF);
        let w_len = (((read_volatile(WLENGTHH as *const u32) & 0xFF) << 8)
            | (read_volatile(WLENGTHL as *const u32) & 0xFF)) as usize;

        let req_type = (bm_req >> 5) & 0x3; // 0 = Standard, 1 = Class

        if req_type == 0 {
            match b_req {
                // GET_STATUS
                0x00 => {
                    self.ep0_start_in(&[0, 0], w_len);
                }
                // CLEAR_FEATURE / SET_FEATURE
                0x01 | 0x03 => {
                    write_volatile(TASKS_EP0STATUS as *mut u32, 1);
                }
                // SET_ADDRESS: handled 100% in hardware on nRF52840! Do NOT touch EP0STATUS!
                0x05 => {}
                // GET_DESCRIPTOR
                0x06 => {
                    let desc_type = (w_val >> 8) as u8;
                    let desc_idx = (w_val & 0xFF) as u8;
                    match desc_type {
                        0x01 => self.ep0_start_in(&DEVICE_DESC, w_len),
                        0x02 => self.ep0_start_in(&CONFIG_DESC, w_len),
                        0x03 => match desc_idx {
                            0 => self.ep0_start_in(&[4, 0x03, 0x09, 0x04], w_len), // en-US
                            1 => self.send_string_desc("Moly OS", w_len),
                            2 => self.send_string_desc("Moly OS XIAO nRF52840", w_len),
                            3 => self.send_string_desc("MOLY-NRF52840", w_len),
                            _ => write_volatile(TASKS_EP0STALL as *mut u32, 1),
                        },
                        _ => write_volatile(TASKS_EP0STALL as *mut u32, 1),
                    }
                }
                // GET_CONFIGURATION
                0x08 => {
                    let cfg = if self.configured { 1u8 } else { 0u8 };
                    self.ep0_start_in(&[cfg], w_len);
                }
                // SET_CONFIGURATION
                0x09 => {
                    self.configured = (w_val & 0xFF) != 0;
                    self.ep2_tx_busy = false;
                    if self.configured {
                        write_volatile(EPINEN as *mut u32, (1 << 0) | (1 << 1) | (1 << 2));
                        write_volatile(EPOUTEN as *mut u32, (1 << 0) | (1 << 2));
                        write_volatile(EPDATASTATUS as *mut u32, 0xFFFF_FFFF);
                        // Arm Bulk OUT EP2 to accept RX packets from host
                        write_volatile(SIZE_EPOUT2 as *mut u32, 0);
                    }
                    write_volatile(TASKS_EP0STATUS as *mut u32, 1);
                }
                // GET_INTERFACE
                0x0A => {
                    self.ep0_start_in(&[0], w_len);
                }
                // SET_INTERFACE
                0x0B => {
                    write_volatile(TASKS_EP0STATUS as *mut u32, 1);
                }
                _ => write_volatile(TASKS_EP0STALL as *mut u32, 1),
            }
        } else if req_type == 1 {
            // CDC-ACM Class Requests
            match b_req {
                // SET_LINE_CODING (7 bytes OUT data stage)
                0x20 => {
                    if w_len > 0 && w_len <= 64 {
                        self.ep0_rx_active = true;
                        write_volatile(TASKS_EP0RCVOUT as *mut u32, 1);
                    } else {
                        write_volatile(TASKS_EP0STATUS as *mut u32, 1);
                    }
                }
                // GET_LINE_CODING (7 bytes IN)
                0x21 => {
                    let lc = self.line_coding;
                    self.ep0_start_in(&lc, w_len);
                }
                // SET_CONTROL_LINE_STATE (DTR = bit 0, RTS = bit 1)
                0x22 => {
                    let prev_dtr = self.dtr;
                    self.dtr = (w_val & 1) != 0;
                    if !prev_dtr && self.dtr && self.configured {
                        // Fresh terminal attach: make sure Bulk OUT EP2 is armed
                        write_volatile(SIZE_EPOUT2 as *mut u32, 0);
                    }
                    write_volatile(TASKS_EP0STATUS as *mut u32, 1);
                }
                // SEND_BREAK
                0x23 => {
                    write_volatile(TASKS_EP0STATUS as *mut u32, 1);
                }
                _ => write_volatile(TASKS_EP0STALL as *mut u32, 1),
            }
        } else {
            write_volatile(TASKS_EP0STALL as *mut u32, 1);
        }
    }

    /// Poll all USBD events, deliver incoming Bulk OUT bytes to `on_rx`, and pull outgoing
    /// Bulk IN bytes from `pop_tx`. Returns `(rx_any, request_uf2_reboot)`.
    pub unsafe fn poll<F, G>(&mut self, mut on_rx: F, mut pop_tx: G) -> (bool, bool)
    where
        F: FnMut(&[u8]),
        G: FnMut(&mut [u8]) -> usize,
    {
        // 1. Handle USB Bus Reset
        if read_volatile(EVENTS_USBRESET as *const u32) != 0 {
            write_volatile(EVENTS_USBRESET as *mut u32, 0);
            write_volatile(EVENTS_EP0SETUP as *mut u32, 0);
            write_volatile(EVENTS_EP0DATADONE as *mut u32, 0);
            write_volatile(EVENTS_EPDATA as *mut u32, 0);
            write_volatile(EPDATASTATUS as *mut u32, 0xFFFF_FFFF);
            write_volatile(SHORTS as *mut u32, 0);
            write_volatile(EPINEN as *mut u32, (1 << 0) | (1 << 1) | (1 << 2));
            write_volatile(EPOUTEN as *mut u32, (1 << 0) | (1 << 2));
            self.configured = false;
            self.dtr = false;
            self.ep0_tx_active = false;
            self.ep0_rx_active = false;
            self.ep2_tx_busy = false;
            self.reset_count = self.reset_count.wrapping_add(1);
        }

        // 2. Handle USBEVENT (Suspend / Resume / Wakeup)
        if read_volatile(EVENTS_USBEVENT as *const u32) != 0 {
            write_volatile(EVENTS_USBEVENT as *mut u32, 0);
            let cause = read_volatile(EVENTCAUSE as *const u32);
            if (cause & EVENTCAUSE_SUSPEND) != 0 {
                write_volatile(EVENTCAUSE as *mut u32, EVENTCAUSE_SUSPEND);
            }
            if (cause & EVENTCAUSE_RESUME) != 0 {
                write_volatile(EVENTCAUSE as *mut u32, EVENTCAUSE_RESUME);
                write_volatile(LOWPOWER as *mut u32, 0);
            }
            if (cause & EVENTCAUSE_USBWUALLOWED) != 0 {
                write_volatile(EVENTCAUSE as *mut u32, EVENTCAUSE_USBWUALLOWED);
            }
            if (cause & EVENTCAUSE_READY) != 0 {
                write_volatile(EVENTCAUSE as *mut u32, EVENTCAUSE_READY);
            }
        }

        // 3. Handle EP0 SETUP packet
        if read_volatile(EVENTS_EP0SETUP as *const u32) != 0 {
            write_volatile(EVENTS_EP0SETUP as *mut u32, 0);
            self.handle_setup();
        }

        // 4. Handle EP0 DATA stage completion (multi-packet IN or SET_LINE_CODING OUT)
        if read_volatile(EVENTS_EP0DATADONE as *const u32) != 0 {
            write_volatile(EVENTS_EP0DATADONE as *mut u32, 0);
            if self.ep0_tx_active {
                self.ep0_send_next_chunk();
            } else if self.ep0_rx_active {
                self.ep0_rx_active = false;
                let sz = (read_volatile(SIZE_EPOUT0 as *const u32) & 0x7F) as usize;
                let n = sz.min(64);
                if n > 0 {
                    let ptr = (*core::ptr::addr_of_mut!(EP0_RX_BUF)).0.as_mut_ptr() as u32;
                    write_volatile(EPOUT0_PTR as *mut u32, ptr);
                    write_volatile(EPOUT0_MAXCNT as *mut u32, n as u32);
                    write_volatile(EVENTS_ENDEPOUT0 as *mut u32, 0);
                    compiler_fence(Ordering::Release);
                    write_volatile(TASKS_STARTEPOUT0 as *mut u32, 1);
                    let mut spins = 0u32;
                    while read_volatile(EVENTS_ENDEPOUT0 as *const u32) == 0 && spins < 200_000 {
                        spins += 1;
                    }
                    write_volatile(EVENTS_ENDEPOUT0 as *mut u32, 0);
                    compiler_fence(Ordering::Acquire);
                    if n >= 7 {
                        let rx = &(*core::ptr::addr_of!(EP0_RX_BUF)).0;
                        self.line_coding.copy_from_slice(&rx[..7]);
                        let baud = u32::from_le_bytes([rx[0], rx[1], rx[2], rx[3]]);
                        if baud == 1200 {
                            self.saw_1200 = true;
                        }
                    }
                }
                write_volatile(TASKS_EP0STATUS as *mut u32, 1);
            }
        }

        // 5. Check 1200-baud bootloader reboot trigger (host touched 1200 baud & closed port)
        if self.configured && self.saw_1200 && !self.dtr {
            return (false, true);
        }

        // 6. Bulk EP2 IN completion & Bulk EP2 OUT reception
        let mut rx_any = false;
        if self.configured {
            let status = read_volatile(EPDATASTATUS as *const u32);
            if read_volatile(EVENTS_EPDATA as *const u32) != 0 {
                write_volatile(EVENTS_EPDATA as *mut u32, 0);
            }

            // EP2 IN done (bit 2)
            if (status & (1 << 2)) != 0 {
                write_volatile(EPDATASTATUS as *mut u32, 1 << 2);
                self.ep2_tx_busy = false;
            }

            // EP2 OUT data arrived (bit 16 + 2 = bit 18)
            if (status & (1 << 18)) != 0 {
                write_volatile(EPDATASTATUS as *mut u32, 1 << 18);
                let sz = (read_volatile(SIZE_EPOUT2 as *const u32) & 0x7F) as usize;
                let n = sz.min(64);
                if n > 0 {
                    let ptr = (*core::ptr::addr_of_mut!(EP2_RX_BUF)).0.as_mut_ptr() as u32;
                    write_volatile(EPOUT2_PTR as *mut u32, ptr);
                    write_volatile(EPOUT2_MAXCNT as *mut u32, n as u32);
                    write_volatile(EVENTS_ENDEPOUT2 as *mut u32, 0);
                    compiler_fence(Ordering::Release);
                    write_volatile(TASKS_STARTEPOUT2 as *mut u32, 1);
                    let mut spins = 0u32;
                    while read_volatile(EVENTS_ENDEPOUT2 as *const u32) == 0 && spins < 200_000 {
                        spins += 1;
                    }
                    write_volatile(EVENTS_ENDEPOUT2 as *mut u32, 0);
                    compiler_fence(Ordering::Acquire);
                    let rx_arr = &(*core::ptr::addr_of!(EP2_RX_BUF)).0;
                    on_rx(&rx_arr[..n]);
                    rx_any = true;
                }
                // Re-arm Bulk OUT EP2 for next host packet
                write_volatile(SIZE_EPOUT2 as *mut u32, 0);
            }

            // Start Bulk EP2 IN transfer only once host terminal asserts DTR
            if self.dtr && !self.ep2_tx_busy {
                let tx_slice = &mut (*core::ptr::addr_of_mut!(EP2_TX_BUF)).0;
                let n = pop_tx(tx_slice);
                if n > 0 {
                    let ptr = tx_slice.as_ptr() as u32;
                    write_volatile(EPIN2_PTR as *mut u32, ptr);
                    write_volatile(EPIN2_MAXCNT as *mut u32, n as u32);
                    write_volatile(EVENTS_ENDEPIN2 as *mut u32, 0);
                    self.ep2_tx_busy = true;
                    compiler_fence(Ordering::Release);
                    write_volatile(TASKS_STARTEPIN2 as *mut u32, 1);
                    let mut spins = 0u32;
                    while read_volatile(EVENTS_ENDEPIN2 as *const u32) == 0 && spins < 200_000 {
                        spins += 1;
                    }
                    write_volatile(EVENTS_ENDEPIN2 as *mut u32, 0);
                    compiler_fence(Ordering::Acquire);
                }
            }
        }

        (rx_any, false)
    }
}
