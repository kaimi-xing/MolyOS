//! ESP32-C3 native USB-Serial/JTAG controller driver (`esp32c3::USB_DEVICE`, `0x6004_3000`).
//!
//! Enables single-cable plug-and-play console over the built-in USB-C port on boards
//! without an external USB-to-UART bridge (e.g. Seeed Studio XIAO ESP32-C3, ESPr Developer C3).
//!
//! Design highlights for dual real-silicon + QEMU safety:
//! - Never asserts `usb_device_rst` during init so ROM-enumerated Windows/Linux COM ports
//!   stay continuously connected.
//! - Detects whether a USB host is active (`SOF` frame counter / raw flag); in QEMU or
//!   unplugged battery operation, TX returns immediately in nanoseconds with zero overhead.
//! - Uses a 4 ms bounded wait + automatic stall latch (`TX_STALLED`) if USB power is attached
//!   without a host serial terminal open — prevents blocking the RTOS scheduler, and
//!   automatically resumes the instant a terminal opens the COM port.
//! - Packs up to 64 bytes per USB Full-Speed packet, flushing immediately on `\n` or within
//!   <= 1 ms via the 1 kHz SYSTIMER tick (`poll_flush`), giving both high throughput and
//!   zero-lag interactive echo / `moly> ` prompts.

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::timer;

static HOST_ACTIVE: AtomicBool = AtomicBool::new(false);
static TX_STALLED: AtomicBool = AtomicBool::new(false);
static TX_PENDING: AtomicU8 = AtomicU8::new(0);

pub fn init() {
    unsafe {
        let sys = esp32c3::SYSTEM::steal();
        // Ensure clock is enabled without resetting the already-enumerated USB PHY.
        sys.perip_clk_en0()
            .modify(|_, w| w.usb_device_clk_en().set_bit());

        let usb = esp32c3::USB_DEVICE::steal();
        // Clear stale RX/error interrupts (leave SOF detection intact).
        usb.int_clr().write(|w| {
            w.serial_out_recv_pkt()
                .clear_bit_by_one()
                .serial_in_empty()
                .clear_bit_by_one()
        });
        // Fire CPU interrupt whenever the host sends any console bytes over USB-C.
        usb.int_ena().write(|w| w.serial_out_recv_pkt().set_bit());
    }
}

#[inline]
fn host_is_present() -> bool {
    if HOST_ACTIVE.load(Ordering::Relaxed) {
        return true;
    }
    unsafe {
        let usb = esp32c3::USB_DEVICE::steal();
        if usb.fram_num().read().sof_frame_index().bits() != 0
            || usb.int_raw().read().sof().bit_is_set()
        {
            HOST_ACTIVE.store(true, Ordering::Relaxed);
            return true;
        }
    }
    false
}

pub fn write_byte(byte: u8) {
    if !host_is_present() {
        return;
    }

    unsafe {
        let usb = esp32c3::USB_DEVICE::steal();
        let deadline = timer::now_us().saturating_add(4_000);

        loop {
            if !usb.ep1_conf().read().serial_in_ep_data_free().bit_is_set() {
                if TX_STALLED.load(Ordering::Relaxed) {
                    return;
                }
                while !usb.ep1_conf().read().serial_in_ep_data_free().bit_is_set() {
                    if timer::now_us() >= deadline {
                        TX_STALLED.store(true, Ordering::Relaxed);
                        return;
                    }
                    core::hint::spin_loop();
                }
            } else {
                TX_STALLED.store(false, Ordering::Relaxed);
            }

            // Guard FIFO write + flush against the 1 kHz tick `poll_flush()`.
            let saved = moly_arch_riscv32::irq_save_disable();
            if usb.ep1_conf().read().serial_in_ep_data_free().bit_is_set() {
                usb.ep1().write(|w| w.rdwr_byte().bits(byte));
                let count = TX_PENDING.load(Ordering::Relaxed).saturating_add(1);
                if count >= 64 || !usb.ep1_conf().read().serial_in_ep_data_free().bit_is_set() {
                    // Hardware auto-commits a full 64-byte USB FS packet.
                    TX_PENDING.store(0, Ordering::Relaxed);
                } else if byte == b'\n' {
                    usb.ep1_conf().write(|w| w.wr_done().set_bit());
                    TX_PENDING.store(0, Ordering::Relaxed);
                } else {
                    TX_PENDING.store(count, Ordering::Relaxed);
                }
                moly_arch_riscv32::irq_restore(saved);
                return;
            }
            moly_arch_riscv32::irq_restore(saved);
            if timer::now_us() >= deadline {
                TX_STALLED.store(true, Ordering::Relaxed);
                return;
            }
        }
    }
}

/// Called from the 1 kHz SYSTIMER trap handler (IRQs already masked) to flush any
/// short buffered output such as interactive keystroke echoes or `moly> ` prompts.
#[inline]
pub fn poll_flush() {
    if TX_PENDING.load(Ordering::Relaxed) == 0 {
        return;
    }
    unsafe {
        let usb = esp32c3::USB_DEVICE::steal();
        if usb.ep1_conf().read().serial_in_ep_data_free().bit_is_set() {
            usb.ep1_conf().write(|w| w.wr_done().set_bit());
            TX_PENDING.store(0, Ordering::Relaxed);
        }
    }
}

pub fn read_byte() -> Option<u8> {
    unsafe {
        let usb = esp32c3::USB_DEVICE::steal();
        if usb.ep1_conf().read().serial_out_ep_data_avail().bit_is_set() {
            HOST_ACTIVE.store(true, Ordering::Relaxed);
            TX_STALLED.store(false, Ordering::Relaxed);
            Some(usb.ep1().read().rdwr_byte().bits())
        } else {
            None
        }
    }
}

pub fn clear_rx_irq() {
    unsafe {
        let usb = esp32c3::USB_DEVICE::steal();
        usb.int_clr()
            .write(|w| w.serial_out_recv_pkt().clear_bit_by_one());
    }
}
