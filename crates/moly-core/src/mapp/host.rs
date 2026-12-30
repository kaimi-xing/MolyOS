//! Sandboxed host API ("env" import bridge) exposed to Wasm32 `.mapp` Rust apps.
//!
//! Every pointer passed by a guest `.mapp` is strictly bounds-checked against the
//! guest's own `LinearMemory` before touching any kernel subsystem, and every
//! hardware call routes through `moly-core`'s `HAL v1` (gracefully degrading on
//! boards without a given peripheral).

use alloc::format;
use alloc::string::String;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::adc;
use crate::evt;
use crate::fs;
use crate::gpio;
use crate::hal::{self, GpioMode};
use crate::i2c;
use crate::ipc::{self, IpcMsg};
use crate::kv;
use crate::link;
use crate::logbuf;
use crate::mapp::parser::WasmVal;
use crate::mapp::vm::LinearMemory;
use crate::net;
use crate::print;
use crate::pwm;
use crate::spi;
use crate::sys;
use crate::task;
use crate::time;
use crate::uart1;

fn read_guest_bytes<'a>(mem: &'a mut LinearMemory, ptr: i32, len: i32) -> Result<&'a [u8], String> {
    if ptr < 0 || len < 0 {
        return Err(String::from("host call: negative pointer or length"));
    }
    mem.read_bytes(ptr as u32, len as u32)
}

fn read_guest_str<'a>(mem: &'a mut LinearMemory, ptr: i32, len: i32) -> Result<&'a str, String> {
    let bytes = read_guest_bytes(mem, ptr, len)?;
    core::str::from_utf8(bytes).map_err(|_| String::from("host call: invalid UTF-8 string"))
}

fn write_guest_bytes(mem: &mut LinearMemory, ptr: i32, cap: i32, data: &[u8]) -> Result<i32, String> {
    if ptr < 0 || cap < 0 {
        return Err(String::from("host call: negative output pointer or capacity"));
    }
    let n = data.len().min(cap as usize);
    mem.write_bytes(ptr as u32, &data[..n])?;
    Ok(n as i32)
}

fn arg_i32(args: &[WasmVal], idx: usize) -> Result<i32, String> {
    args.get(idx)
        .ok_or_else(|| String::from("host call: missing i32 argument"))?
        .as_i32()
        .map_err(String::from)
}

fn arg_i64(args: &[WasmVal], idx: usize) -> Result<i64, String> {
    args.get(idx)
        .ok_or_else(|| String::from("host call: missing i64 argument"))?
        .as_i64()
        .map_err(String::from)
}

/// Dispatch a Wasm host import call (`module == "env"`).
pub fn invoke_host(
    module: &str,
    name: &str,
    args: &[WasmVal],
    mem: &mut LinearMemory,
    cancel: Option<&AtomicBool>,
) -> Result<Option<WasmVal>, String> {
    if module != "env" {
        return Err(format!("unsupported host import module '{}::{}'", module, name));
    }

    match name {
        // --- Console & Structured Telemetry ---
        "moly_print" => {
            let len = arg_i32(args, 1)?;
            if len > 4096 {
                return Err(String::from("sandbox trap: moly_print slice exceeds 4 KiB cap"));
            }
            let s = read_guest_str(mem, arg_i32(args, 0)?, len)?;
            print!("{}", s);
            Ok(None)
        }
        "moly_evt_kv_i64" => {
            let topic = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let key = String::from(read_guest_str(mem, arg_i32(args, 2)?, arg_i32(args, 3)?)?);
            let val = arg_i64(args, 4)?;
            let val_s = format!("{}", val);
            let line = evt::format_kv(&topic, &[(&key, &val_s)]);
            evt::emit_line(&line);
            Ok(None)
        }
        "moly_evt_kv_str" => {
            let val_len = arg_i32(args, 5)?;
            if val_len > 512 {
                return Err(String::from("sandbox trap: evt string value exceeds 512 B cap"));
            }
            let topic = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let key = String::from(read_guest_str(mem, arg_i32(args, 2)?, arg_i32(args, 3)?)?);
            let val = String::from(read_guest_str(mem, arg_i32(args, 4)?, val_len)?);
            let q = evt::json_string(&val);
            let line = evt::format_kv(&topic, &[(&key, &q)]);
            evt::emit_line(&line);
            Ok(None)
        }

        // --- Monotonic Time, Sleep, Cancellation, RNG & Power ---
        "moly_now_ms" => Ok(Some(WasmVal::I64(time::now_ms() as i64))),
        "moly_now_us" => Ok(Some(WasmVal::I64(time::now_us() as i64))),
        "moly_epoch_s" => Ok(Some(WasmVal::I64(time::epoch_s() as i64))),
        "moly_is_cancelled" => {
            let c = task::is_current_cancelled()
                || cancel.is_some_and(|f| f.load(Ordering::Acquire));
            Ok(Some(WasmVal::I32(if c { 1 } else { 0 })))
        }
        "moly_sleep_ms" => {
            let ms = arg_i32(args, 0)?.max(0) as u64;
            let deadline = time::now_us().saturating_add(ms.saturating_mul(1_000));
            while time::now_us() < deadline {
                if task::is_current_cancelled()
                    || cancel.is_some_and(|f| f.load(Ordering::Acquire))
                {
                    return Ok(Some(WasmVal::I32(1)));
                }
                let next = time::now_us().saturating_add(20_000).min(deadline);
                task::sleep_until_us(next);
            }
            Ok(Some(WasmVal::I32(0)))
        }
        "moly_rand_u32" => Ok(Some(WasmVal::I32(sys::rand_u32() as i32))),
        "moly_power_sleep_ms" => {
            let ms = arg_i32(args, 0)?.clamp(10, 3_600_000) as u32;
            match sys::light_sleep_ms(ms) {
                Ok(elapsed) => Ok(Some(WasmVal::I32(elapsed as i32))),
                Err(_) => Ok(Some(WasmVal::I32(-1))),
            }
        }

        // --- GPIO ---
        "moly_gpio_mode" => {
            let pin = arg_i32(args, 0)?;
            let mode = match arg_i32(args, 1)? {
                0 => GpioMode::Input,
                1 => GpioMode::Output,
                2 => GpioMode::InputPullUp,
                3 => GpioMode::InputPullDown,
                _ => return Ok(Some(WasmVal::I32(-2))),
            };
            if !(0..=255).contains(&pin) {
                return Ok(Some(WasmVal::I32(-2)));
            }
            let rc = if gpio::set_mode(pin as u8, mode).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_gpio_set" => {
            let pin = arg_i32(args, 0)?;
            let high = arg_i32(args, 1)? != 0;
            if !(0..=255).contains(&pin) {
                return Ok(Some(WasmVal::I32(-2)));
            }
            let rc = if gpio::write(pin as u8, high).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_gpio_get" => {
            let pin = arg_i32(args, 0)?;
            if !(0..=255).contains(&pin) {
                return Ok(Some(WasmVal::I32(-2)));
            }
            let rc = match gpio::read(pin as u8) {
                Ok(true) => 1,
                Ok(false) => 0,
                Err(_) => -1,
            };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_gpio_toggle" => {
            let pin = arg_i32(args, 0)?;
            if !(0..=255).contains(&pin) {
                return Ok(Some(WasmVal::I32(-2)));
            }
            let rc = match gpio::toggle(pin as u8) {
                Ok(true) => 1,
                Ok(false) => 0,
                Err(_) => -1,
            };
            Ok(Some(WasmVal::I32(rc)))
        }

        // --- PWM & Servo ---
        "moly_pwm_setup" => {
            let ch = arg_i32(args, 0)? as u8;
            let pin = arg_i32(args, 1)? as u8;
            let freq = arg_i32(args, 2)?.max(1) as u32;
            let rc = if pwm::setup(ch, pin, freq).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_pwm_duty_pm" => {
            let ch = arg_i32(args, 0)? as u8;
            let pm = arg_i32(args, 1)?.clamp(0, 1000) as u16;
            let rc = if pwm::duty_permille(ch, pm).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_pwm_servo" => {
            let ch = arg_i32(args, 0)? as u8;
            let deg = arg_i32(args, 1)?.clamp(0, 180) as u16;
            let rc = if pwm::servo_angle(ch, deg).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_pwm_off" => {
            let ch = arg_i32(args, 0)? as u8;
            let rc = if pwm::off(ch).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }

        // --- ADC ---
        "moly_adc_read_mv" => {
            let pin = arg_i32(args, 0)? as u8;
            let rc = match adc::read_mv(pin) {
                Ok(mv) => mv as i32,
                Err(_) => -1,
            };
            Ok(Some(WasmVal::I32(rc)))
        }

        // --- I2C ---
        "moly_i2c_on" => {
            let sda = arg_i32(args, 0)? as u8;
            let scl = arg_i32(args, 1)? as u8;
            let hz = arg_i32(args, 2)?.max(10_000) as u32;
            let rc = if i2c::on(sda, scl, hz).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_i2c_write" => {
            let addr = arg_i32(args, 0)? as u8;
            let data = alloc::vec::Vec::from(read_guest_bytes(mem, arg_i32(args, 1)?, arg_i32(args, 2)?)?);
            let rc = if i2c::write(addr, &data).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_i2c_read" => {
            let addr = arg_i32(args, 0)? as u8;
            let out_ptr = arg_i32(args, 1)?;
            let len = arg_i32(args, 2)?.clamp(0, 256) as usize;
            let mut buf = alloc::vec![0u8; len];
            match i2c::read(addr, &mut buf) {
                Ok(()) => {
                    let n = write_guest_bytes(mem, out_ptr, len as i32, &buf)?;
                    Ok(Some(WasmVal::I32(n)))
                }
                Err(_) => Ok(Some(WasmVal::I32(-1))),
            }
        }

        // --- SPI ---
        "moly_spi_on" => {
            let sck = arg_i32(args, 0)? as u8;
            let mosi = arg_i32(args, 1)? as u8;
            let miso = arg_i32(args, 2)? as u8;
            let cs_i = arg_i32(args, 3)?;
            let cs = if cs_i < 0 { None } else { Some(cs_i as u8) };
            let hz = arg_i32(args, 4)?.max(10_000) as u32;
            let mode = arg_i32(args, 5)?.clamp(0, 3) as u8;
            let rc = if spi::on(sck, mosi, miso, cs, hz, mode).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_spi_xfer" => {
            let tx_ptr = arg_i32(args, 0)?;
            let rx_ptr = arg_i32(args, 1)?;
            let len = arg_i32(args, 2)?.clamp(0, 256) as usize;
            let tx = alloc::vec::Vec::from(read_guest_bytes(mem, tx_ptr, len as i32)?);
            let mut rx = alloc::vec![0u8; len];
            match spi::transfer(&tx, &mut rx) {
                Ok(()) => {
                    let n = write_guest_bytes(mem, rx_ptr, len as i32, &rx)?;
                    Ok(Some(WasmVal::I32(n)))
                }
                Err(_) => Ok(Some(WasmVal::I32(-1))),
            }
        }

        // --- MolyFS & Flash KV ---
        "moly_fs_write" => {
            let name = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let data = alloc::vec::Vec::from(read_guest_bytes(mem, arg_i32(args, 2)?, arg_i32(args, 3)?)?);
            let flags = fs::get_entry(&name).map(|e| e.flags).unwrap_or(0);
            let rc = match fs::write(&name, &data, flags) {
                Ok(e) => e.size as i32,
                Err(_) => -1,
            };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_fs_append" => {
            let name = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let data = alloc::vec::Vec::from(read_guest_bytes(mem, arg_i32(args, 2)?, arg_i32(args, 3)?)?);
            let rc = match fs::append(&name, &data) {
                Ok(e) => e.size as i32,
                Err(_) => -1,
            };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_fs_read" => {
            let name = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let out_ptr = arg_i32(args, 2)?;
            let out_cap = arg_i32(args, 3)?;
            match fs::read(&name) {
                Ok((_, data)) => Ok(Some(WasmVal::I32(write_guest_bytes(mem, out_ptr, out_cap, &data)?))),
                Err(_) => Ok(Some(WasmVal::I32(-1))),
            }
        }
        "moly_kv_get" => {
            let key = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let out_ptr = arg_i32(args, 2)?;
            let out_cap = arg_i32(args, 3)?;
            match kv::get(&key) {
                Some(val) => Ok(Some(WasmVal::I32(write_guest_bytes(mem, out_ptr, out_cap, val.as_bytes())?))),
                None => Ok(Some(WasmVal::I32(-1))),
            }
        }
        "moly_kv_set" => {
            let key = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let val = String::from(read_guest_str(mem, arg_i32(args, 2)?, arg_i32(args, 3)?)?);
            let rc = if kv::set(&key, &val).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }

        // --- Native Wireless (Wi-Fi / MQTT / BLE) ---
        "moly_wifi_connected" => Ok(Some(WasmVal::I32(if net::wifi_status().connected { 1 } else { 0 }))),
        "moly_wifi_connect_kv" => {
            let Some(ssid) = kv::get("wifi_ssid") else {
                return Ok(Some(WasmVal::I32(-1)));
            };
            let pass = kv::get("wifi_pass").unwrap_or_default();
            let rc = if net::wifi_connect(&ssid, &pass, 15_000).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_wifi_ensure" => {
            let retries = arg_i32(args, 0)?.clamp(1, 5) as u8;
            let rc = if net::wifi_ensure(retries).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_wifi_off" => {
            let rc = if net::wifi_off().is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_mqtt_pub" => {
            let topic = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let payload = alloc::vec::Vec::from(read_guest_bytes(mem, arg_i32(args, 2)?, arg_i32(args, 3)?)?);
            let rc = if net::mqtt_publish(&topic, &payload, false).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_ble_scan" => {
            let ms = arg_i32(args, 0)?.clamp(500, 15_000) as u32;
            let rc = match net::ble_scan(ms) {
                Ok(devs) => devs.len() as i32,
                Err(_) => -1,
            };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_ble_adv_start" => {
            let name = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let interval = arg_i32(args, 2)?.clamp(20, 10_240) as u16;
            let rc = if net::ble_adv_start(&name, interval, &[]).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_ble_adv_stop" => {
            let rc = if net::ble_adv_stop().is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }

        // --- Board Introspection (Cross-Chip Self-Organizing .mapp) ---
        "moly_board_caps" => Ok(Some(WasmVal::I32(hal::caps().0 as i32))),
        "moly_board_name" => {
            let out_ptr = arg_i32(args, 0)?;
            let out_cap = arg_i32(args, 1)?;
            let n = write_guest_bytes(mem, out_ptr, out_cap, hal::info().board_name.as_bytes())?;
            Ok(Some(WasmVal::I32(n)))
        }
        "moly_board_arch" => {
            let out_ptr = arg_i32(args, 0)?;
            let out_cap = arg_i32(args, 1)?;
            let n = write_guest_bytes(mem, out_ptr, out_cap, hal::info().arch_name.as_bytes())?;
            Ok(Some(WasmVal::I32(n)))
        }

        // --- Auxiliary UART1 Bus (Direct Inter-MCU Serial Link) ---
        "moly_uart1_on" => {
            let baud = arg_i32(args, 0)?.clamp(1_200, 2_000_000) as u32;
            let tx_i = arg_i32(args, 1)?;
            let rx_i = arg_i32(args, 2)?;
            let tx = if tx_i < 0 { None } else { Some(tx_i as u8) };
            let rx = if rx_i < 0 { None } else { Some(rx_i as u8) };
            let rc = if uart1::on(baud, tx, rx).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_uart1_off" => {
            uart1::off();
            Ok(Some(WasmVal::I32(0)))
        }
        "moly_uart1_send" => {
            let data = alloc::vec::Vec::from(read_guest_bytes(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let rc = match uart1::send_bytes(&data) {
                Ok(n) => n as i32,
                Err(_) => -1,
            };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_uart1_recv" => {
            let out_ptr = arg_i32(args, 0)?;
            let out_cap = arg_i32(args, 1)?;
            let timeout_ms = arg_i32(args, 2)?.clamp(0, 30_000) as u64;
            match uart1::recv_bytes(timeout_ms, cancel) {
                Ok(bytes) => Ok(Some(WasmVal::I32(write_guest_bytes(mem, out_ptr, out_cap, &bytes)?))),
                Err("interrupted (Ctrl+C)") => Ok(Some(WasmVal::I32(-2))),
                Err(_) => Ok(Some(WasmVal::I32(-1))),
            }
        }

        // --- Blocking IPC Named Queues (Multi-Task / Multi-.mapp Coordination) ---
        "moly_ipc_send" => {
            let topic_len = arg_i32(args, 1)?;
            let payload_len = arg_i32(args, 3)?;
            if topic_len < 0 || payload_len < 0 {
                return Err(String::from("host call: negative IPC string length"));
            }
            if (payload_len as usize) > ipc::MAX_MSG_BYTES {
                return Ok(Some(WasmVal::I32(-2)));
            }
            let topic = String::from(read_guest_str(mem, arg_i32(args, 0)?, topic_len)?);
            let payload = String::from(read_guest_str(mem, arg_i32(args, 2)?, payload_len)?);
            let rc = if ipc::send(&topic, IpcMsg::Str(payload)).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_ipc_recv" => {
            let topic = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let out_ptr = arg_i32(args, 2)?;
            let out_cap = arg_i32(args, 3)?;
            let timeout_ms = arg_i32(args, 4)?.clamp(0, 60_000) as u64;
            match ipc::recv(&topic, timeout_ms, cancel) {
                Ok(Some(IpcMsg::Str(s))) => {
                    Ok(Some(WasmVal::I32(write_guest_bytes(mem, out_ptr, out_cap, s.as_bytes())?)))
                }
                Ok(Some(IpcMsg::Int(v))) => {
                    let s = format!("{}", v);
                    Ok(Some(WasmVal::I32(write_guest_bytes(mem, out_ptr, out_cap, s.as_bytes())?)))
                }
                Ok(None) => Ok(Some(WasmVal::I32(-1))),
                Err(_) => Ok(Some(WasmVal::I32(-2))),
            }
        }

        // --- Bidirectional HTTP & MQTT Client ---
        "moly_http_get" => {
            let url = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let out_ptr = arg_i32(args, 2)?;
            let out_cap = arg_i32(args, 3)?;
            let timeout_ms = arg_i32(args, 4)?.clamp(1_000, 30_000) as u32;
            match net::http_get(&url, timeout_ms) {
                Ok(resp) if (200..300).contains(&resp.status) => {
                    Ok(Some(WasmVal::I32(write_guest_bytes(mem, out_ptr, out_cap, resp.body.as_bytes())?)))
                }
                Ok(resp) => Ok(Some(WasmVal::I32(-(resp.status as i32)))),
                Err(_) => Ok(Some(WasmVal::I32(-1))),
            }
        }
        "moly_http_post" => {
            let url = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let body = String::from(read_guest_str(mem, arg_i32(args, 2)?, arg_i32(args, 3)?)?);
            let out_ptr = arg_i32(args, 4)?;
            let out_cap = arg_i32(args, 5)?;
            let timeout_ms = arg_i32(args, 6)?.clamp(1_000, 30_000) as u32;
            match net::http_post(&url, &body, timeout_ms) {
                Ok(resp) if (200..300).contains(&resp.status) => {
                    Ok(Some(WasmVal::I32(write_guest_bytes(mem, out_ptr, out_cap, resp.body.as_bytes())?)))
                }
                Ok(resp) => Ok(Some(WasmVal::I32(-(resp.status as i32)))),
                Err(_) => Ok(Some(WasmVal::I32(-1))),
            }
        }
        "moly_mqtt_connect" => {
            let host = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let port = arg_i32(args, 2)?.clamp(1, 65_535) as u16;
            let cid = String::from(read_guest_str(mem, arg_i32(args, 3)?, arg_i32(args, 4)?)?);
            let u_ptr = arg_i32(args, 5)?;
            let u_len = arg_i32(args, 6)?;
            let p_ptr = arg_i32(args, 7)?;
            let p_len = arg_i32(args, 8)?;
            let user = if u_len > 0 {
                Some(String::from(read_guest_str(mem, u_ptr, u_len)?))
            } else {
                None
            };
            let pass = if p_len > 0 {
                Some(String::from(read_guest_str(mem, p_ptr, p_len)?))
            } else {
                None
            };
            let rc = if net::mqtt_connect(
                &host,
                port,
                &cid,
                user.as_deref(),
                pass.as_deref(),
                10_000,
            )
            .is_ok()
            {
                0
            } else {
                -1
            };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_mqtt_sub" => {
            let topic = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let rc = if net::mqtt_subscribe(&topic).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_mqtt_recv" => {
            let topic_ptr = arg_i32(args, 0)?;
            let topic_cap = arg_i32(args, 1)?;
            let payload_ptr = arg_i32(args, 2)?;
            let payload_cap = arg_i32(args, 3)?;
            let timeout_ms = arg_i32(args, 4)?.clamp(0, 60_000) as u32;
            match net::mqtt_recv(timeout_ms) {
                Ok(Some((topic, payload))) => {
                    let tn = write_guest_bytes(mem, topic_ptr, topic_cap, topic.as_bytes())? & 0x7FFF;
                    let pn = write_guest_bytes(mem, payload_ptr, payload_cap, payload.as_bytes())? & 0xFFFF;
                    Ok(Some(WasmVal::I32((tn << 16) | pn)))
                }
                Ok(None) => Ok(Some(WasmVal::I32(-1))),
                Err(_) => Ok(Some(WasmVal::I32(-2))),
            }
        }
        "moly_mqtt_close" => {
            let rc = if net::mqtt_close().is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }

        // --- Persistent Offline Ring-Log Spool (`MolyFS v2`) ---
        "moly_logbuf_push" => {
            let name = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let line = String::from(read_guest_str(mem, arg_i32(args, 2)?, arg_i32(args, 3)?)?);
            let max_bytes = arg_i32(args, 4)?.max(0) as usize;
            let rc = match logbuf::push(&name, &line, max_bytes) {
                Ok(st) => st.lines as i32,
                Err(_) => -1,
            };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_logbuf_count" => {
            let name = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            Ok(Some(WasmVal::I32(logbuf::count(&name) as i32)))
        }
        "moly_logbuf_peek" => {
            let name = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let max_lines = arg_i32(args, 2)?.clamp(0, 64) as usize;
            let out_ptr = arg_i32(args, 3)?;
            let out_cap = arg_i32(args, 4)?;
            match logbuf::peek(&name, max_lines) {
                Ok(lines) => {
                    let joined = lines.join("\n");
                    Ok(Some(WasmVal::I32(write_guest_bytes(
                        mem,
                        out_ptr,
                        out_cap,
                        joined.as_bytes(),
                    )?)))
                }
                Err(_) => Ok(Some(WasmVal::I32(-1))),
            }
        }
        "moly_logbuf_pop" => {
            let name = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let n = arg_i32(args, 2)?.clamp(0, 1024) as usize;
            let rc = match logbuf::pop(&name, n) {
                Ok(removed) => removed as i32,
                Err(_) => -1,
            };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_logbuf_clear" => {
            let name = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let rc = match logbuf::clear(&name) {
                Ok(cleared) => cleared as i32,
                Err(_) => -1,
            };
            Ok(Some(WasmVal::I32(rc)))
        }

        // --- MolyLink v1 Inter-MCU CRC16 Cluster Protocol ---
        "moly_link_on" => {
            let baud = arg_i32(args, 0)?.clamp(1_200, 2_000_000) as u32;
            let rc = if link::on(baud).is_ok() { 0 } else { -1 };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_link_off" => {
            link::off();
            Ok(Some(WasmVal::I32(0)))
        }
        "moly_link_node_id" => {
            let out_ptr = arg_i32(args, 0)?;
            let out_cap = arg_i32(args, 1)?;
            let id = link::node_id();
            Ok(Some(WasmVal::I32(write_guest_bytes(mem, out_ptr, out_cap, id.as_bytes())?)))
        }
        "moly_link_ping" => {
            let target = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let out_ptr = arg_i32(args, 2)?;
            let out_cap = arg_i32(args, 3)?;
            let timeout_ms = arg_i32(args, 4)?.clamp(200, 15_000) as u64;
            match link::ping(&target, timeout_ms, cancel) {
                Ok((f, _rtt)) => {
                    let s = format!("{}:{}", f.topic, f.payload);
                    Ok(Some(WasmVal::I32(write_guest_bytes(mem, out_ptr, out_cap, s.as_bytes())?)))
                }
                Err(_) => Ok(Some(WasmVal::I32(-1))),
            }
        }
        "moly_link_telemetry" => {
            let topic = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let payload = String::from(read_guest_str(mem, arg_i32(args, 2)?, arg_i32(args, 3)?)?);
            let rc = match link::send_telemetry(&topic, &payload) {
                Ok(seq) => seq as i32,
                Err(_) => -1,
            };
            Ok(Some(WasmVal::I32(rc)))
        }
        "moly_link_cmd" => {
            let target = String::from(read_guest_str(mem, arg_i32(args, 0)?, arg_i32(args, 1)?)?);
            let command = String::from(read_guest_str(mem, arg_i32(args, 2)?, arg_i32(args, 3)?)?);
            let out_ptr = arg_i32(args, 4)?;
            let out_cap = arg_i32(args, 5)?;
            let timeout_ms = arg_i32(args, 6)?.clamp(300, 15_000) as u64;
            match link::send_cmd(&target, &command, timeout_ms, cancel) {
                Ok(f) => Ok(Some(WasmVal::I32(write_guest_bytes(
                    mem,
                    out_ptr,
                    out_cap,
                    f.payload.as_bytes(),
                )?))),
                Err(_) => Ok(Some(WasmVal::I32(-1))),
            }
        }
        "moly_link_recv" => {
            let topic_ptr = arg_i32(args, 0)?;
            let topic_cap = arg_i32(args, 1)?;
            let payload_ptr = arg_i32(args, 2)?;
            let payload_cap = arg_i32(args, 3)?;
            let timeout_ms = arg_i32(args, 4)?.clamp(0, 30_000) as u64;
            match link::recv_frame(timeout_ms, cancel) {
                Ok(Some(f)) => {
                    let tn = write_guest_bytes(mem, topic_ptr, topic_cap, f.topic.as_bytes())? & 0x7FFF;
                    let pn = write_guest_bytes(mem, payload_ptr, payload_cap, f.payload.as_bytes())? & 0xFFFF;
                    Ok(Some(WasmVal::I32((tn << 16) | pn)))
                }
                Ok(None) => Ok(Some(WasmVal::I32(-1))),
                Err(_) => Ok(Some(WasmVal::I32(-2))),
            }
        }

        _ => Err(format!("unknown host import '{}::{}'", module, name)),
    }
}
