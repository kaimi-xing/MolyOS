//! `moly-sdk` — Safe, zero-dependency `no_std` Rust SDK for Moly OS `.mapp` apps.
//!
//! Compile any standard Rust crate with `--target wasm32-unknown-unknown --release`
//! and push the resulting 2–8 KiB `.mapp` binary onto ESP32-C3, ARM Cortex-M3,
//! RISC-V 32, or 64-bit RISC-V with zero kernel reflashing and full memory sandboxing.

#![no_std]

use core::fmt;

/// Raw host-import ABI bridged by `moly-core/src/mapp/host.rs` (`env` module).
pub mod raw {
    #[link(wasm_import_module = "env")]
    extern "C" {
        pub fn moly_print(ptr: *const u8, len: i32);
        pub fn moly_evt_kv_i64(
            topic_ptr: *const u8,
            topic_len: i32,
            key_ptr: *const u8,
            key_len: i32,
            val: i64,
        );
        pub fn moly_evt_kv_str(
            topic_ptr: *const u8,
            topic_len: i32,
            key_ptr: *const u8,
            key_len: i32,
            val_ptr: *const u8,
            val_len: i32,
        );

        pub fn moly_now_ms() -> i64;
        pub fn moly_now_us() -> i64;
        pub fn moly_epoch_s() -> i64;
        pub fn moly_sleep_ms(ms: i32) -> i32;
        pub fn moly_is_cancelled() -> i32;
        pub fn moly_rand_u32() -> i32;
        pub fn moly_power_sleep_ms(ms: i32) -> i32;

        pub fn moly_gpio_mode(pin: i32, mode: i32) -> i32;
        pub fn moly_gpio_set(pin: i32, high: i32) -> i32;
        pub fn moly_gpio_get(pin: i32) -> i32;
        pub fn moly_gpio_toggle(pin: i32) -> i32;

        pub fn moly_pwm_setup(ch: i32, pin: i32, freq_hz: i32) -> i32;
        pub fn moly_pwm_duty_pm(ch: i32, permille: i32) -> i32;
        pub fn moly_pwm_servo(ch: i32, deg: i32) -> i32;
        pub fn moly_pwm_off(ch: i32) -> i32;

        pub fn moly_adc_read_mv(pin: i32) -> i32;

        pub fn moly_i2c_on(sda: i32, scl: i32, freq_hz: i32) -> i32;
        pub fn moly_i2c_write(addr: i32, ptr: *const u8, len: i32) -> i32;
        pub fn moly_i2c_read(addr: i32, out_ptr: *mut u8, len: i32) -> i32;

        pub fn moly_spi_on(sck: i32, mosi: i32, miso: i32, cs: i32, hz: i32, mode: i32) -> i32;
        pub fn moly_spi_xfer(tx_ptr: *const u8, rx_ptr: *mut u8, len: i32) -> i32;

        pub fn moly_fs_write(
            name_ptr: *const u8,
            name_len: i32,
            data_ptr: *const u8,
            data_len: i32,
        ) -> i32;
        pub fn moly_fs_append(
            name_ptr: *const u8,
            name_len: i32,
            data_ptr: *const u8,
            data_len: i32,
        ) -> i32;
        pub fn moly_fs_read(
            name_ptr: *const u8,
            name_len: i32,
            out_ptr: *mut u8,
            out_cap: i32,
        ) -> i32;

        pub fn moly_kv_get(
            key_ptr: *const u8,
            key_len: i32,
            out_ptr: *mut u8,
            out_cap: i32,
        ) -> i32;
        pub fn moly_kv_set(
            key_ptr: *const u8,
            key_len: i32,
            val_ptr: *const u8,
            val_len: i32,
        ) -> i32;

        pub fn moly_wifi_connected() -> i32;
        pub fn moly_wifi_connect_kv() -> i32;
        pub fn moly_wifi_ensure(max_retries: i32) -> i32;
        pub fn moly_wifi_off() -> i32;
        pub fn moly_mqtt_pub(
            topic_ptr: *const u8,
            topic_len: i32,
            payload_ptr: *const u8,
            payload_len: i32,
        ) -> i32;
        pub fn moly_ble_scan(duration_ms: i32) -> i32;
        pub fn moly_ble_adv_start(name_ptr: *const u8, name_len: i32, interval_ms: i32) -> i32;
        pub fn moly_ble_adv_stop() -> i32;

        pub fn moly_board_caps() -> i32;
        pub fn moly_board_name(out_ptr: *mut u8, out_cap: i32) -> i32;
        pub fn moly_board_arch(out_ptr: *mut u8, out_cap: i32) -> i32;

        pub fn moly_uart1_on(baud: i32, tx_pin: i32, rx_pin: i32) -> i32;
        pub fn moly_uart1_off() -> i32;
        pub fn moly_uart1_send(ptr: *const u8, len: i32) -> i32;
        pub fn moly_uart1_recv(out_ptr: *mut u8, out_cap: i32, timeout_ms: i32) -> i32;

        pub fn moly_ipc_send(
            topic_ptr: *const u8,
            topic_len: i32,
            payload_ptr: *const u8,
            payload_len: i32,
        ) -> i32;
        pub fn moly_ipc_recv(
            topic_ptr: *const u8,
            topic_len: i32,
            out_ptr: *mut u8,
            out_cap: i32,
            timeout_ms: i32,
        ) -> i32;

        pub fn moly_http_get(
            url_ptr: *const u8,
            url_len: i32,
            out_ptr: *mut u8,
            out_cap: i32,
            timeout_ms: i32,
        ) -> i32;
        pub fn moly_http_post(
            url_ptr: *const u8,
            url_len: i32,
            body_ptr: *const u8,
            body_len: i32,
            out_ptr: *mut u8,
            out_cap: i32,
            timeout_ms: i32,
        ) -> i32;
        pub fn moly_mqtt_connect(
            host_ptr: *const u8,
            host_len: i32,
            port: i32,
            client_id_ptr: *const u8,
            client_id_len: i32,
            user_ptr: *const u8,
            user_len: i32,
            pass_ptr: *const u8,
            pass_len: i32,
        ) -> i32;
        pub fn moly_mqtt_sub(topic_ptr: *const u8, topic_len: i32) -> i32;
        pub fn moly_mqtt_recv(
            topic_out_ptr: *mut u8,
            topic_cap: i32,
            payload_out_ptr: *mut u8,
            payload_cap: i32,
            timeout_ms: i32,
        ) -> i32;
        pub fn moly_mqtt_close() -> i32;

        pub fn moly_logbuf_push(
            name_ptr: *const u8,
            name_len: i32,
            line_ptr: *const u8,
            line_len: i32,
            max_bytes: i32,
        ) -> i32;
        pub fn moly_logbuf_count(name_ptr: *const u8, name_len: i32) -> i32;
        pub fn moly_logbuf_peek(
            name_ptr: *const u8,
            name_len: i32,
            max_lines: i32,
            out_ptr: *mut u8,
            out_cap: i32,
        ) -> i32;
        pub fn moly_logbuf_pop(name_ptr: *const u8, name_len: i32, n: i32) -> i32;
        pub fn moly_logbuf_clear(name_ptr: *const u8, name_len: i32) -> i32;

        pub fn moly_link_on(baud: i32) -> i32;
        pub fn moly_link_off() -> i32;
        pub fn moly_link_node_id(out_ptr: *mut u8, out_cap: i32) -> i32;
        pub fn moly_link_ping(
            target_ptr: *const u8,
            target_len: i32,
            out_ptr: *mut u8,
            out_cap: i32,
            timeout_ms: i32,
        ) -> i32;
        pub fn moly_link_telemetry(
            topic_ptr: *const u8,
            topic_len: i32,
            payload_ptr: *const u8,
            payload_len: i32,
        ) -> i32;
        pub fn moly_link_cmd(
            target_ptr: *const u8,
            target_len: i32,
            cmd_ptr: *const u8,
            cmd_len: i32,
            out_ptr: *mut u8,
            out_cap: i32,
            timeout_ms: i32,
        ) -> i32;
        pub fn moly_link_recv(
            topic_ptr: *mut u8,
            topic_cap: i32,
            payload_ptr: *mut u8,
            payload_cap: i32,
            timeout_ms: i32,
        ) -> i32;
    }
}

/// Write a raw UTF-8 string directly to the Moly OS console.
#[inline]
pub fn write_str(s: &str) {
    unsafe { raw::moly_print(s.as_ptr(), s.len() as i32) }
}

/// Stack-buffered `core::fmt::Write` sink (zero heap allocation required).
pub struct ConsoleWriter {
    buf: [u8; 160],
    len: usize,
}

impl ConsoleWriter {
    pub const fn new() -> Self {
        Self {
            buf: [0u8; 160],
            len: 0,
        }
    }

    pub fn flush(&mut self) {
        if self.len > 0 {
            if let Ok(s) = core::str::from_utf8(&self.buf[..self.len]) {
                write_str(s);
            }
            self.len = 0;
        }
    }
}

impl fmt::Write for ConsoleWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        if bytes.len() >= self.buf.len() {
            self.flush();
            write_str(s);
            return Ok(());
        }
        if self.len + bytes.len() > self.buf.len() {
            self.flush();
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }
}

#[doc(hidden)]
pub fn _print_args(args: fmt::Arguments<'_>) {
    let mut w = ConsoleWriter::new();
    let _ = fmt::write(&mut w, args);
    w.flush();
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::_print_args(core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! println {
    () => { $crate::write_str("\n") };
    ($($arg:tt)*) => {{
        $crate::_print_args(core::format_args!($($arg)*));
        $crate::write_str("\n");
    }};
}

/// Trap cleanly out of the Wasm32 sandbox (used by `#[panic_handler]`).
#[inline(always)]
pub fn trap() -> ! {
    #[cfg(target_arch = "wasm32")]
    {
        core::arch::wasm32::unreachable()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        loop {}
    }
}

/// Declare the entrypoint `fn() -> i32` and safe sandbox panic handler for a `.mapp` crate.
///
/// ```ignore
/// #![no_std]
/// #![forbid(unsafe_code)]
/// use moly_sdk::{println, time};
///
/// moly_sdk::app!(main);
///
/// fn main() -> i32 {
///     println!("Hello from Rust on Moly OS!");
///     0
/// }
/// ```
#[macro_export]
macro_rules! app {
    ($entry:ident) => {
        #[no_mangle]
        pub extern "C" fn moly_main() -> i32 {
            $entry()
        }

        #[cfg(target_arch = "wasm32")]
        #[panic_handler]
        fn __moly_app_panic(_info: &core::panic::PanicInfo) -> ! {
            $crate::trap()
        }
    };
}

pub mod time {
    use super::raw;

    #[inline]
    pub fn now_ms() -> u64 {
        unsafe { raw::moly_now_ms() as u64 }
    }

    #[inline]
    pub fn now_us() -> u64 {
        unsafe { raw::moly_now_us() as u64 }
    }

    #[inline]
    pub fn epoch_s() -> u64 {
        unsafe { raw::moly_epoch_s() as u64 }
    }

    /// Cooperatively sleep for `ms` milliseconds. Returns `true` if the task was cancelled.
    #[inline]
    pub fn sleep_ms(ms: u32) -> bool {
        unsafe { raw::moly_sleep_ms(ms as i32) != 0 }
    }

    #[inline]
    pub fn is_cancelled() -> bool {
        unsafe { raw::moly_is_cancelled() != 0 }
    }
}

pub mod sys {
    use super::raw;

    #[inline]
    pub fn rand_u32() -> u32 {
        unsafe { raw::moly_rand_u32() as u32 }
    }
}

pub mod power {
    use super::raw;

    /// Enter clock-scaled WFI light sleep (`HAL v1` PowerOps). Returns elapsed ms or `Err`.
    #[inline]
    pub fn sleep_ms(ms: u32) -> Result<u32, ()> {
        let rc = unsafe { raw::moly_power_sleep_ms(ms as i32) };
        if rc >= 0 { Ok(rc as u32) } else { Err(()) }
    }
}

pub mod evt {
    use super::raw;

    #[inline]
    pub fn kv_i64(topic: &str, key: &str, val: i64) {
        unsafe {
            raw::moly_evt_kv_i64(
                topic.as_ptr(),
                topic.len() as i32,
                key.as_ptr(),
                key.len() as i32,
                val,
            );
        }
    }

    #[inline]
    pub fn kv_str(topic: &str, key: &str, val: &str) {
        unsafe {
            raw::moly_evt_kv_str(
                topic.as_ptr(),
                topic.len() as i32,
                key.as_ptr(),
                key.len() as i32,
                val.as_ptr(),
                val.len() as i32,
            );
        }
    }
}

pub mod gpio {
    use super::raw;

    #[repr(i32)]
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Mode {
        Input = 0,
        Output = 1,
        PullUp = 2,
        PullDown = 3,
    }

    pub fn mode(pin: u8, m: Mode) -> Result<(), ()> {
        if unsafe { raw::moly_gpio_mode(pin as i32, m as i32) } == 0 { Ok(()) } else { Err(()) }
    }

    pub fn set(pin: u8, high: bool) -> Result<(), ()> {
        if unsafe { raw::moly_gpio_set(pin as i32, if high { 1 } else { 0 }) } == 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub fn get(pin: u8) -> Result<bool, ()> {
        let rc = unsafe { raw::moly_gpio_get(pin as i32) };
        if rc >= 0 { Ok(rc != 0) } else { Err(()) }
    }

    pub fn toggle(pin: u8) -> Result<bool, ()> {
        let rc = unsafe { raw::moly_gpio_toggle(pin as i32) };
        if rc >= 0 { Ok(rc != 0) } else { Err(()) }
    }
}

pub mod pwm {
    use super::raw;

    pub fn setup(ch: u8, pin: u8, freq_hz: u32) -> Result<(), ()> {
        if unsafe { raw::moly_pwm_setup(ch as i32, pin as i32, freq_hz as i32) } == 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub fn duty_pm(ch: u8, permille: u16) -> Result<(), ()> {
        if unsafe { raw::moly_pwm_duty_pm(ch as i32, permille as i32) } == 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub fn servo(ch: u8, deg: u16) -> Result<(), ()> {
        if unsafe { raw::moly_pwm_servo(ch as i32, deg as i32) } == 0 { Ok(()) } else { Err(()) }
    }

    pub fn off(ch: u8) -> Result<(), ()> {
        if unsafe { raw::moly_pwm_off(ch as i32) } == 0 { Ok(()) } else { Err(()) }
    }
}

pub mod adc {
    use super::raw;

    pub fn read_mv(pin: u8) -> Result<u32, ()> {
        let rc = unsafe { raw::moly_adc_read_mv(pin as i32) };
        if rc >= 0 { Ok(rc as u32) } else { Err(()) }
    }
}

pub mod i2c {
    use super::raw;

    pub fn on(sda: u8, scl: u8, freq_hz: u32) -> Result<(), ()> {
        if unsafe { raw::moly_i2c_on(sda as i32, scl as i32, freq_hz as i32) } == 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub fn write(addr: u8, data: &[u8]) -> Result<(), ()> {
        if unsafe { raw::moly_i2c_write(addr as i32, data.as_ptr(), data.len() as i32) } == 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub fn read(addr: u8, buf: &mut [u8]) -> Result<usize, ()> {
        let rc = unsafe { raw::moly_i2c_read(addr as i32, buf.as_mut_ptr(), buf.len() as i32) };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }
}

pub mod spi {
    use super::raw;

    pub fn on(sck: u8, mosi: u8, miso: u8, cs: Option<u8>, freq_hz: u32, mode: u8) -> Result<(), ()> {
        let cs_i = cs.map(|p| p as i32).unwrap_or(-1);
        if unsafe { raw::moly_spi_on(sck as i32, mosi as i32, miso as i32, cs_i, freq_hz as i32, mode as i32) } == 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub fn transfer(tx: &[u8], rx: &mut [u8]) -> Result<usize, ()> {
        let n = tx.len().min(rx.len());
        let rc = unsafe { raw::moly_spi_xfer(tx.as_ptr(), rx.as_mut_ptr(), n as i32) };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }
}

pub mod fs {
    use super::raw;

    pub fn write(name: &str, data: &[u8]) -> Result<usize, ()> {
        let rc = unsafe {
            raw::moly_fs_write(
                name.as_ptr(),
                name.len() as i32,
                data.as_ptr(),
                data.len() as i32,
            )
        };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }

    pub fn append(name: &str, data: &[u8]) -> Result<usize, ()> {
        let rc = unsafe {
            raw::moly_fs_append(
                name.as_ptr(),
                name.len() as i32,
                data.as_ptr(),
                data.len() as i32,
            )
        };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }

    pub fn read(name: &str, out: &mut [u8]) -> Result<usize, ()> {
        let rc = unsafe {
            raw::moly_fs_read(
                name.as_ptr(),
                name.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
            )
        };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }
}

pub mod kv {
    use super::raw;

    pub fn get(key: &str, out: &mut [u8]) -> Result<usize, ()> {
        let rc = unsafe {
            raw::moly_kv_get(
                key.as_ptr(),
                key.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
            )
        };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }

    pub fn set(key: &str, val: &str) -> Result<(), ()> {
        let rc = unsafe {
            raw::moly_kv_set(
                key.as_ptr(),
                key.len() as i32,
                val.as_ptr(),
                val.len() as i32,
            )
        };
        if rc == 0 { Ok(()) } else { Err(()) }
    }
}

pub mod wireless {
    use super::raw;

    pub fn wifi_connected() -> bool {
        unsafe { raw::moly_wifi_connected() != 0 }
    }

    pub fn wifi_connect_kv() -> Result<(), ()> {
        if unsafe { raw::moly_wifi_connect_kv() } == 0 { Ok(()) } else { Err(()) }
    }

    /// Ensure Wi-Fi is online with an IPv4 lease, reconnecting from Flash KV with bounded retries.
    pub fn wifi_ensure(max_retries: u8) -> Result<(), ()> {
        if unsafe { raw::moly_wifi_ensure(max_retries as i32) } == 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub fn wifi_off() -> Result<(), ()> {
        if unsafe { raw::moly_wifi_off() } == 0 { Ok(()) } else { Err(()) }
    }

    pub fn mqtt_pub(topic: &str, payload: &[u8]) -> Result<(), ()> {
        let rc = unsafe {
            raw::moly_mqtt_pub(
                topic.as_ptr(),
                topic.len() as i32,
                payload.as_ptr(),
                payload.len() as i32,
            )
        };
        if rc == 0 { Ok(()) } else { Err(()) }
    }

    pub fn ble_scan(duration_ms: u32) -> Result<usize, ()> {
        let rc = unsafe { raw::moly_ble_scan(duration_ms as i32) };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }

    pub fn ble_adv_start(name: &str, interval_ms: u16) -> Result<(), ()> {
        let rc = unsafe {
            raw::moly_ble_adv_start(name.as_ptr(), name.len() as i32, interval_ms as i32)
        };
        if rc == 0 { Ok(()) } else { Err(()) }
    }

    pub fn ble_adv_stop() -> Result<(), ()> {
        if unsafe { raw::moly_ble_adv_stop() } == 0 { Ok(()) } else { Err(()) }
    }

    pub fn http_get(url: &str, out: &mut [u8], timeout_ms: u32) -> Result<usize, i32> {
        let rc = unsafe {
            raw::moly_http_get(
                url.as_ptr(),
                url.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
                timeout_ms as i32,
            )
        };
        if rc >= 0 { Ok(rc as usize) } else { Err(rc) }
    }

    pub fn http_post(url: &str, body: &str, out: &mut [u8], timeout_ms: u32) -> Result<usize, i32> {
        let rc = unsafe {
            raw::moly_http_post(
                url.as_ptr(),
                url.len() as i32,
                body.as_ptr(),
                body.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
                timeout_ms as i32,
            )
        };
        if rc >= 0 { Ok(rc as usize) } else { Err(rc) }
    }

    pub fn mqtt_connect(
        host: &str,
        port: u16,
        client_id: &str,
        user: Option<&str>,
        pass: Option<&str>,
    ) -> Result<(), ()> {
        let (u_ptr, u_len) = match user {
            Some(s) => (s.as_ptr(), s.len() as i32),
            None => (core::ptr::null(), 0),
        };
        let (p_ptr, p_len) = match pass {
            Some(s) => (s.as_ptr(), s.len() as i32),
            None => (core::ptr::null(), 0),
        };
        let rc = unsafe {
            raw::moly_mqtt_connect(
                host.as_ptr(),
                host.len() as i32,
                port as i32,
                client_id.as_ptr(),
                client_id.len() as i32,
                u_ptr,
                u_len,
                p_ptr,
                p_len,
            )
        };
        if rc == 0 { Ok(()) } else { Err(()) }
    }

    pub fn mqtt_sub(topic: &str) -> Result<(), ()> {
        let rc = unsafe { raw::moly_mqtt_sub(topic.as_ptr(), topic.len() as i32) };
        if rc == 0 { Ok(()) } else { Err(()) }
    }

    /// Receive the next subscribed MQTT message. Returns `Ok(Some((topic_len, payload_len)))`,
    /// `Ok(None)` on timeout, or `Err(())` on transport error.
    pub fn mqtt_recv(
        topic_buf: &mut [u8],
        payload_buf: &mut [u8],
        timeout_ms: u32,
    ) -> Result<Option<(usize, usize)>, ()> {
        let rc = unsafe {
            raw::moly_mqtt_recv(
                topic_buf.as_mut_ptr(),
                topic_buf.len() as i32,
                payload_buf.as_mut_ptr(),
                payload_buf.len() as i32,
                timeout_ms as i32,
            )
        };
        if rc >= 0 {
            let tn = ((rc as u32) >> 16) as usize;
            let pn = ((rc as u32) & 0xFFFF) as usize;
            Ok(Some((tn, pn)))
        } else if rc == -1 {
            Ok(None)
        } else {
            Err(())
        }
    }

    pub fn mqtt_close() -> Result<(), ()> {
        if unsafe { raw::moly_mqtt_close() } == 0 { Ok(()) } else { Err(()) }
    }
}

/// Board & HAL v1 capability introspection for cross-chip self-organizing `.mapp` apps.
pub mod board {
    use super::raw;

    pub mod caps {
        pub const GPIO: u32 = 1 << 0;
        pub const GPIO_EXTI: u32 = 1 << 1;
        pub const UART1: u32 = 1 << 2;
        pub const SPI: u32 = 1 << 3;
        pub const PWM: u32 = 1 << 4;
        pub const I2C: u32 = 1 << 5;
        pub const ADC: u32 = 1 << 6;
        pub const FLASH_KV: u32 = 1 << 7;
        pub const FLASH_FS: u32 = 1 << 8;
        pub const WDT: u32 = 1 << 9;
        pub const WIFI: u32 = 1 << 10;
        pub const NET: u32 = 1 << 11;
        pub const MQTT: u32 = 1 << 12;
        pub const BLE: u32 = 1 << 13;
        pub const POWER: u32 = 1 << 14;
    }

    #[inline]
    pub fn caps() -> u32 {
        unsafe { raw::moly_board_caps() as u32 }
    }

    #[inline]
    pub fn has_cap(flag: u32) -> bool {
        (caps() & flag) == flag
    }

    pub fn name(buf: &mut [u8]) -> &str {
        let n = unsafe { raw::moly_board_name(buf.as_mut_ptr(), buf.len() as i32) };
        if n > 0 {
            core::str::from_utf8(&buf[..(n as usize).min(buf.len())]).unwrap_or("unknown")
        } else {
            "unknown"
        }
    }

    pub fn arch(buf: &mut [u8]) -> &str {
        let n = unsafe { raw::moly_board_arch(buf.as_mut_ptr(), buf.len() as i32) };
        if n > 0 {
            core::str::from_utf8(&buf[..(n as usize).min(buf.len())]).unwrap_or("unknown")
        } else {
            "unknown"
        }
    }
}

/// Auxiliary UART1 bus for direct 3-wire inter-MCU communication (`TX<->RX`, `GND`).
pub mod uart1 {
    use super::raw;

    pub fn on(baud: u32, tx_pin: Option<u8>, rx_pin: Option<u8>) -> Result<(), ()> {
        let tx = tx_pin.map(|p| p as i32).unwrap_or(-1);
        let rx = rx_pin.map(|p| p as i32).unwrap_or(-1);
        if unsafe { raw::moly_uart1_on(baud as i32, tx, rx) } == 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub fn off() {
        unsafe {
            let _ = raw::moly_uart1_off();
        }
    }

    pub fn send(data: &[u8]) -> Result<usize, ()> {
        let rc = unsafe { raw::moly_uart1_send(data.as_ptr(), data.len() as i32) };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }

    pub fn recv(out: &mut [u8], timeout_ms: u32) -> Result<usize, ()> {
        let rc = unsafe { raw::moly_uart1_recv(out.as_mut_ptr(), out.len() as i32, timeout_ms as i32) };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }
}

/// Blocking named IPC channels for multi-task / multi-`.mapp` collaboration on the same board.
pub mod ipc {
    use super::raw;

    pub fn send(topic: &str, payload: &str) -> Result<(), ()> {
        let rc = unsafe {
            raw::moly_ipc_send(
                topic.as_ptr(),
                topic.len() as i32,
                payload.as_ptr(),
                payload.len() as i32,
            )
        };
        if rc == 0 { Ok(()) } else { Err(()) }
    }

    /// Receive a UTF-8 message from `topic`. Returns `Ok(Some(len))`, `Ok(None)` on timeout,
    /// or `Err(())` if cancelled/errored.
    pub fn recv(topic: &str, out: &mut [u8], timeout_ms: u32) -> Result<Option<usize>, ()> {
        let rc = unsafe {
            raw::moly_ipc_recv(
                topic.as_ptr(),
                topic.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
                timeout_ms as i32,
            )
        };
        if rc >= 0 {
            Ok(Some(rc as usize))
        } else if rc == -1 {
            Ok(None)
        } else {
            Err(())
        }
    }
}

/// Persistent offline store-and-forward ring-log spool built on `MolyFS v2`.
///
/// Survives Wi-Fi dropouts and power cuts: sample into `logbuf::push`, reconnect with
/// `wireless::wifi_ensure`, flush over HTTPS/MQTTS, then commit with `logbuf::pop`.
pub mod logbuf {
    use super::raw;

    pub const DEFAULT_SPOOL: &str = "spool.log";
    pub const DEFAULT_MAX_BYTES: usize = 32_768;

    /// Append one record line to `name` (pass `""` for `"spool.log"`), evicting oldest lines
    /// if the spool exceeds `max_bytes` (`0` = default 32 KiB). Returns total buffered lines.
    pub fn push(name: &str, line: &str, max_bytes: usize) -> Result<usize, ()> {
        let rc = unsafe {
            raw::moly_logbuf_push(
                name.as_ptr(),
                name.len() as i32,
                line.as_ptr(),
                line.len() as i32,
                max_bytes as i32,
            )
        };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }

    #[inline]
    pub fn count(name: &str) -> usize {
        let rc = unsafe { raw::moly_logbuf_count(name.as_ptr(), name.len() as i32) };
        if rc > 0 { rc as usize } else { 0 }
    }

    /// Peek up to `max_lines` oldest records (newline-separated) into `out`.
    pub fn peek(name: &str, max_lines: usize, out: &mut [u8]) -> Result<usize, ()> {
        let rc = unsafe {
            raw::moly_logbuf_peek(
                name.as_ptr(),
                name.len() as i32,
                max_lines as i32,
                out.as_mut_ptr(),
                out.len() as i32,
            )
        };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }

    /// Atomically remove the oldest `n` committed records after a successful upload.
    pub fn pop(name: &str, n: usize) -> Result<usize, ()> {
        let rc = unsafe { raw::moly_logbuf_pop(name.as_ptr(), name.len() as i32, n as i32) };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }

    pub fn clear(name: &str) -> Result<usize, ()> {
        let rc = unsafe { raw::moly_logbuf_clear(name.as_ptr(), name.len() as i32) };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }
}

/// `MolyLink v1` — Framed CRC16-CCITT inter-MCU cluster protocol over 3-wire `UART1`.
pub mod link {
    use super::raw;

    pub fn on(baud: u32) -> Result<(), ()> {
        if unsafe { raw::moly_link_on(baud as i32) } == 0 { Ok(()) } else { Err(()) }
    }

    pub fn off() {
        unsafe { let _ = raw::moly_link_off(); }
    }

    pub fn node_id(buf: &mut [u8]) -> &str {
        let n = unsafe { raw::moly_link_node_id(buf.as_mut_ptr(), buf.len() as i32) };
        if n > 0 {
            core::str::from_utf8(&buf[..(n as usize).min(buf.len())]).unwrap_or("moly-node")
        } else {
            "moly-node"
        }
    }

    pub fn ping(target: &str, out: &mut [u8], timeout_ms: u32) -> Result<usize, ()> {
        let rc = unsafe {
            raw::moly_link_ping(
                target.as_ptr(),
                target.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
                timeout_ms as i32,
            )
        };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }

    pub fn telemetry(topic: &str, payload: &str) -> Result<u8, ()> {
        let rc = unsafe {
            raw::moly_link_telemetry(
                topic.as_ptr(),
                topic.len() as i32,
                payload.as_ptr(),
                payload.len() as i32,
            )
        };
        if rc >= 0 { Ok(rc as u8) } else { Err(()) }
    }

    pub fn cmd(target: &str, command: &str, out: &mut [u8], timeout_ms: u32) -> Result<usize, ()> {
        let rc = unsafe {
            raw::moly_link_cmd(
                target.as_ptr(),
                target.len() as i32,
                command.as_ptr(),
                command.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
                timeout_ms as i32,
            )
        };
        if rc >= 0 { Ok(rc as usize) } else { Err(()) }
    }

    pub fn recv(
        topic_buf: &mut [u8],
        payload_buf: &mut [u8],
        timeout_ms: u32,
    ) -> Result<Option<(usize, usize)>, ()> {
        let rc = unsafe {
            raw::moly_link_recv(
                topic_buf.as_mut_ptr(),
                topic_buf.len() as i32,
                payload_buf.as_mut_ptr(),
                payload_buf.len() as i32,
                timeout_ms as i32,
            )
        };
        if rc >= 0 {
            let tn = ((rc as u32) >> 16) as usize;
            let pn = ((rc as u32) & 0xFFFF) as usize;
            Ok(Some((tn, pn)))
        } else if rc == -1 {
            Ok(None)
        } else {
            Err(())
        }
    }
}
