//! Hardware peripheral shell commands (GPIO, SPI, UART1, PWM, I2C, ADC, IPC).

use alloc::string::String;
use alloc::vec::Vec;

use crate::adc;
use crate::gpio;
use crate::hal::{GpioEdge, GpioMode};
use crate::i2c;
use crate::ipc;
use crate::link;
use crate::pwm;
use crate::spi;
use crate::uart;
use crate::uart1;
use crate::println;

pub(super) fn cmd_gpio(rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() || tokens[0] == "status" {
        let pins = gpio::active_pins();
        if pins.is_empty() {
            println!("No GPIO pins configured yet. Try: gpio mode 8 out  or  run blink 8 250");
            return;
        }
        println!("\x1b[1;36mPIN     MODE           LEVEL         TOGGLES   IRQ       IRQS\x1b[0m");
        println!("------------------------------------------------------------------");
        for p in pins {
            let mode_str = match p.mode {
                Some(GpioMode::Output) => "OUTPUT       ",
                Some(GpioMode::Input) => "INPUT        ",
                Some(GpioMode::InputPullUp) => "INPUT_PULLUP ",
                Some(GpioMode::InputPullDown) => "INPUT_PULLDN ",
                None => "UNCONFIGURED ",
            };
            let lvl_str = if p.level {
                "\x1b[1;32mHIGH (1) [*]\x1b[0m"
            } else {
                "\x1b[90mLOW  (0) [ ]\x1b[0m"
            };
            let irq_str = match p.irq_edge {
                GpioEdge::Off => "OFF    ",
                GpioEdge::Rising => "RISING ",
                GpioEdge::Falling => "FALLING",
                GpioEdge::Any => "ANY    ",
            };
            println!(
                "GPIO{:<3} {}  {}  {:<9} {}  {}",
                p.pin, mode_str, lvl_str, p.toggles, irq_str, p.irqs
            );
        }
        return;
    }

    match tokens[0] {
        "mode" => {
            if tokens.len() < 3 {
                println!("Usage: gpio mode <pin> <in|out|pu|pd>");
                return;
            }
            let Ok(pin) = tokens[1].parse::<u8>() else {
                println!("Invalid pin number");
                return;
            };
            let mode = match tokens[2] {
                "out" | "output" => GpioMode::Output,
                "in" | "input" => GpioMode::Input,
                "pu" | "pullup" => GpioMode::InputPullUp,
                "pd" | "pulldown" => GpioMode::InputPullDown,
                _ => {
                    println!("Invalid mode: use in, out, pu, or pd");
                    return;
                }
            };
            match gpio::set_mode(pin, mode) {
                Ok(()) => println!("[gpio] GPIO{} configured as {:?}", pin, mode),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        "set" => {
            if tokens.len() < 3 {
                println!("Usage: gpio set <pin> <0|1>");
                return;
            }
            let Ok(pin) = tokens[1].parse::<u8>() else {
                println!("Invalid pin number");
                return;
            };
            let high = match tokens[2] {
                "1" | "high" | "on" => true,
                "0" | "low" | "off" => false,
                _ => {
                    println!("Invalid level: use 0 or 1");
                    return;
                }
            };
            match gpio::write(pin, high) {
                Ok(()) => println!("[gpio] GPIO{} <- {}", pin, if high { "HIGH (1)" } else { "LOW (0)" }),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        "get" => {
            let Some(Ok(pin)) = tokens.get(1).map(|s| s.parse::<u8>()) else {
                println!("Usage: gpio get <pin>");
                return;
            };
            match gpio::read(pin) {
                Ok(v) => println!("[gpio] GPIO{} == {}", pin, if v { "HIGH (1)" } else { "LOW (0)" }),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        "toggle" => {
            let Some(Ok(pin)) = tokens.get(1).map(|s| s.parse::<u8>()) else {
                println!("Usage: gpio toggle <pin>");
                return;
            };
            match gpio::toggle(pin) {
                Ok(v) => println!("[gpio] GPIO{} toggled -> {}", pin, if v { "HIGH (1)" } else { "LOW (0)" }),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        "irq" => {
            if tokens.len() < 3 {
                println!("Usage: gpio irq <pin> <rising|falling|any|off>");
                return;
            }
            let Ok(pin) = tokens[1].parse::<u8>() else {
                println!("Invalid pin number");
                return;
            };
            let edge = match tokens[2] {
                "rising" | "rise" | "pos" => GpioEdge::Rising,
                "falling" | "fall" | "neg" => GpioEdge::Falling,
                "any" | "both" => GpioEdge::Any,
                "off" | "none" | "0" => GpioEdge::Off,
                _ => {
                    println!("Invalid edge: use rising, falling, any, or off");
                    return;
                }
            };
            match gpio::set_irq(pin, edge) {
                Ok(()) => println!("[gpio] GPIO{} EXTI interrupt = {:?}", pin, edge),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        "wait" => {
            if tokens.len() < 3 {
                println!("Usage: gpio wait <pin> <rising|falling|any> [timeout_ms=5000]");
                return;
            }
            let Ok(pin) = tokens[1].parse::<u8>() else {
                println!("Invalid pin number");
                return;
            };
            let edge = match tokens[2] {
                "rising" | "rise" | "pos" => GpioEdge::Rising,
                "falling" | "fall" | "neg" => GpioEdge::Falling,
                "any" | "both" => GpioEdge::Any,
                _ => {
                    println!("Invalid edge: use rising, falling, or any");
                    return;
                }
            };
            let timeout_ms = tokens
                .get(3)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(5000);
            uart::set_foreground_busy(true);
            let res = gpio::wait_edge(pin, edge, timeout_ms, Some(uart::foreground_cancel_flag()));
            uart::set_foreground_busy(false);
            match res {
                Ok(true) => println!(
                    "\x1b[32m[gpio]\x1b[0m GPIO{} {:?} edge fired! (count={})",
                    pin,
                    edge,
                    gpio::irq_count(pin)
                ),
                Ok(false) => println!("[gpio] GPIO{} wait timed out ({} ms)", pin, timeout_ms),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        _ => println!("Usage: gpio [status | mode <p> <m> | set <p> <0|1> | get <p> | toggle <p> | irq <p> <edge> | wait <p> <edge> [ms]]"),
    }
}

pub(super) fn cmd_spi(rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() || tokens[0] == "status" {
        let st = spi::status();
        let cs_desc = match st.cs_pin {
            Some(c) => alloc::format!("GPIO{}", c),
            None => String::from("manual"),
        };
        println!(
            "[spi] state={} | SCK=GPIO{} MOSI=GPIO{} MISO=GPIO{} CS={} | {} Hz | mode={} | loopback={}",
            if st.enabled { "ON" } else { "OFF" },
            st.sck_pin,
            st.mosi_pin,
            st.miso_pin,
            cs_desc,
            st.freq_hz,
            st.mode,
            st.loopback
        );
        return;
    }

    match tokens[0] {
        "on" => {
            if tokens.len() < 4 {
                println!("Usage: spi on <sck> <mosi> <miso> [cs|-] [freq_hz=1000000] [mode=0]");
                return;
            }
            let (Ok(sck), Ok(mosi), Ok(miso)) = (
                tokens[1].parse::<u8>(),
                tokens[2].parse::<u8>(),
                tokens[3].parse::<u8>(),
            ) else {
                println!("Invalid SPI pin numbers");
                return;
            };
            let cs = match tokens.get(4).copied() {
                None | Some("-") | Some("none") => None,
                Some(s) => match s.parse::<u8>() {
                    Ok(p) => Some(p),
                    Err(_) => {
                        println!("Invalid CS pin (use pin number or '-')");
                        return;
                    }
                },
            };
            let freq = tokens
                .get(5)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1_000_000);
            let mode = tokens
                .get(6)
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(0);
            match spi::on(sck, mosi, miso, cs, freq, mode) {
                Ok(st) => println!(
                    "\x1b[32m[spi]\x1b[0m ON  SCK=GPIO{} MOSI=GPIO{} MISO=GPIO{} CS={:?} @ {} Hz (mode {})",
                    st.sck_pin, st.mosi_pin, st.miso_pin, st.cs_pin, st.freq_hz, st.mode
                ),
                Err(e) => println!("\x1b[31m[spi] Error:\x1b[0m {}", e),
            }
        }
        "off" => {
            spi::off();
            println!("\x1b[33m[spi]\x1b[0m OFF");
        }
        "loopback" => {
            let en = match tokens.get(1).copied() {
                Some("on") | Some("1") | Some("true") => true,
                Some("off") | Some("0") | Some("false") => false,
                _ => {
                    println!("Usage: spi loopback <on|off>");
                    return;
                }
            };
            match spi::set_loopback(en) {
                Ok(()) => println!("[spi] Hardware loopback = {}", en),
                Err(e) => println!("\x1b[31m[spi] Error:\x1b[0m {}", e),
            }
        }
        "xfer" | "transfer" => {
            if tokens.len() < 2 {
                println!("Usage: spi xfer <hex bytes...>");
                return;
            }
            let hex_arg = tokens[1..].join(" ");
            match spi::transfer_hex(&hex_arg) {
                Ok(rx) => println!("[spi] RX: {}", rx),
                Err(e) => println!("\x1b[31m[spi] Error:\x1b[0m {}", e),
            }
        }
        _ => println!("Usage: spi [status | on <sck> <mosi> <miso> [cs] [freq] [mode] | loopback <on|off> | xfer <hex> | off]"),
    }
}


pub(super) fn cmd_uart1_status() {
    let st = uart1::status();
    println!(
        "[uart1] state={} | baud={} | TX=GPIO{} RX=GPIO{} | loopback={}  (use 'repl' for uart1::on/send/recv/off)",
        if st.enabled { "ON" } else { "OFF" },
        st.baud,
        st.tx_pin,
        st.rx_pin,
        st.loopback
    );
}

pub(super) fn cmd_pwm(rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() || tokens[0] == "status" {
        let list = pwm::active_channels();
        if list.is_empty() {
            println!("No active PWM channels. Try: pwm setup 0 4 50  or  pwm servo 0 90");
            return;
        }
        println!("CH   PIN     FREQ(Hz)   DUTY");
        println!("-----------------------------------");
        for st in list {
            println!(
                "CH{:<2} GPIO{:<3} {:<10} {}.{}%",
                st.channel,
                st.pin,
                st.freq_hz,
                st.duty_permille / 10,
                st.duty_permille % 10
            );
        }
        return;
    }

    match tokens[0] {
        "setup" => {
            if tokens.len() < 4 {
                println!("Usage: pwm setup <ch 0..5> <pin> <freq_hz>");
                return;
            }
            let (Ok(ch), Ok(pin), Ok(freq)) = (
                tokens[1].parse::<u8>(),
                tokens[2].parse::<u8>(),
                tokens[3].parse::<u32>(),
            ) else {
                println!("Invalid numeric arguments");
                return;
            };
            match pwm::setup(ch, pin, freq) {
                Ok(st) => println!("[pwm] CH{} ready on GPIO{} @ {} Hz", st.channel, st.pin, st.freq_hz),
                Err(e) => println!("[pwm] Error: {}", e),
            }
        }
        "duty" => {
            if tokens.len() < 3 {
                println!("Usage: pwm duty <ch> <percent 0..100>");
                return;
            }
            let (Ok(ch), Ok(pct)) = (tokens[1].parse::<u8>(), tokens[2].parse::<u8>()) else {
                println!("Invalid numeric arguments");
                return;
            };
            match pwm::duty_percent(ch, pct) {
                Ok(()) => println!("[pwm] CH{} duty = {}%", ch, pct),
                Err(e) => println!("[pwm] Error: {}", e),
            }
        }
        "servo" => {
            if tokens.len() < 3 {
                println!("Usage: pwm servo <ch> <angle 0..180>");
                return;
            }
            let (Ok(ch), Ok(deg)) = (tokens[1].parse::<u8>(), tokens[2].parse::<u16>()) else {
                println!("Invalid numeric arguments");
                return;
            };
            match pwm::servo_angle(ch, deg) {
                Ok(pm) => println!("[pwm] CH{} servo -> {} deg ({}.{}% duty)", ch, deg, pm / 10, pm % 10),
                Err(e) => println!("[pwm] Error: {}", e),
            }
        }
        "off" => {
            let Some(Ok(ch)) = tokens.get(1).map(|s| s.parse::<u8>()) else {
                println!("Usage: pwm off <ch>");
                return;
            };
            match pwm::off(ch) {
                Ok(()) => println!("[pwm] CH{} disabled", ch),
                Err(e) => println!("[pwm] Error: {}", e),
            }
        }
        _ => println!("Usage: pwm [status | setup <ch> <pin> <freq> | duty <ch> <pct> | servo <ch> <deg> | off <ch>]"),
    }
}

pub(super) fn cmd_i2c(rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() || tokens[0] == "status" {
        let st = i2c::status();
        println!(
            "[i2c] state={} | SDA=GPIO{} SCL=GPIO{} | freq={} Hz",
            if st.enabled { "ON" } else { "OFF" },
            st.sda_pin,
            st.scl_pin,
            st.freq_hz
        );
        return;
    }

    match tokens[0] {
        "on" => {
            let sda = tokens.get(1).and_then(|s| s.parse::<u8>().ok()).unwrap_or(5);
            let scl = tokens.get(2).and_then(|s| s.parse::<u8>().ok()).unwrap_or(6);
            let freq = tokens
                .get(3)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(100_000);
            match i2c::on(sda, scl, freq) {
                Ok(st) => println!(
                    "[i2c] ON  SDA=GPIO{} SCL=GPIO{} @ {} Hz",
                    st.sda_pin, st.scl_pin, st.freq_hz
                ),
                Err(e) => println!("[i2c] Error: {}", e),
            }
        }
        "off" => {
            i2c::off();
            println!("[i2c] OFF");
        }
        "scan" => match i2c::scan() {
            Ok(devs) => {
                if devs.is_empty() {
                    println!("[i2c] Scan complete (0x08..0x77): no responding devices found");
                } else {
                    println!("[i2c] Found {} device(s):", devs.len());
                    for addr in devs {
                        println!("  0x{:02X}  ({})", addr, i2c::known_device_hint(addr));
                    }
                }
            }
            Err(e) => println!("[i2c] Error: {}", e),
        },
        _ => println!("Usage: i2c [status | on [sda=5] [scl=6] [freq=100000] | scan | off]"),
    }
}

pub(super) fn cmd_adc(rest: &str) {
    let Some(Ok(pin)) = rest.split_whitespace().next().map(|s| s.parse::<u8>()) else {
        println!("Usage: adc <pin 0..4>");
        return;
    };
    match adc::read_raw(pin) {
        Ok(raw) => {
            let mv = ((raw as u32) * 3100) / 4095;
            println!("[adc] GPIO{} = {} / 4095 (~{} mV)", pin, raw, mv);
        }
        Err(e) => println!("[adc] Error: {}", e),
    }
}

pub(super) fn cmd_ipc() {
    let list = ipc::status();
    if list.is_empty() {
        println!("[ipc] No active channels yet (try 'run pipe 3' or 'ipc::send(...)' in repl)");
        return;
    }
    println!("CHANNEL              QUEUED   SENT     DROPPED");
    println!("----------------------------------------------");
    for c in list {
        println!("{:<20} {:<8} {:<8} {}", c.name, c.queued, c.total_sent, c.dropped);
    }
}

pub(super) fn cmd_link(rest: &str) {
    let mut parts = rest.splitn(2, char::is_whitespace);
    let sub = parts.next().unwrap_or("status");
    let arg = parts.next().unwrap_or("").trim();

    match sub {
        "" | "status" => {
            let st = link::status();
            println!("\x1b[1;36m=== MolyLink v1 (CRC16 Inter-MCU Bus) ===\x1b[0m");
            println!("  Node ID    : {}", st.node_id);
            println!("  UART1 Link : {}", if st.enabled { "ON" } else { "OFF" });
            println!(
                "  Responder  : {} (auto-spool={})",
                if st.serving { "SERVING (bg)" } else { "IDLE" },
                if st.auto_spool { "ON" } else { "OFF" }
            );
            println!(
                "  Counters   : TX={} RX={} CRC_ERR={} INBOX={}",
                st.tx_frames, st.rx_frames, st.crc_errors, st.inbox_len
            );
        }
        "on" => {
            let mut it = arg.split_whitespace();
            let baud: u32 = it.next().and_then(|s| s.parse().ok()).unwrap_or(115_200);
            let tx_pin: Option<u8> = it.next().and_then(|s| s.parse().ok());
            let rx_pin: Option<u8> = it.next().and_then(|s| s.parse().ok());
            match link::on_pins(baud, tx_pin, rx_pin) {
                Ok(u) => println!(
                    "\x1b[32m[link]\x1b[0m MolyLink ON @ {} baud (TX=GPIO{} RX=GPIO{}, node_id='{}')",
                    u.baud,
                    u.tx_pin,
                    u.rx_pin,
                    link::node_id()
                ),
                Err(e) => println!("\x1b[31m[link] Error:\x1b[0m {}", e),
            }
        }
        "off" => {
            link::off();
            println!("\x1b[33m[link]\x1b[0m MolyLink OFF");
        }
        "serve" => {
            if arg == "stop" || arg == "off" {
                link::stop_serve();
                println!("\x1b[33m[link]\x1b[0m Responder stopped");
                return;
            }
            if arg == "spool" {
                link::set_auto_spool(true);
            }
            match link::serve_bg() {
                Ok(tid) => println!(
                    "\x1b[32m[link]\x1b[0m Responder online as '{}' (task #{}, auto-spool={})",
                    link::node_id(),
                    tid,
                    if link::status().auto_spool { "ON" } else { "OFF" }
                ),
                Err(e) => println!("\x1b[31m[link] Error:\x1b[0m {}", e),
            }
        }
        "ping" => {
            let mut it = arg.split_whitespace();
            let target = it.next().unwrap_or("*");
            let timeout_ms: u64 = it.next().and_then(|s| s.parse().ok()).unwrap_or(1500);
            uart::set_foreground_busy(true);
            let res = link::ping(target, timeout_ms, Some(uart::foreground_cancel_flag()));
            uart::set_foreground_busy(false);
            match res {
                Ok((f, rtt_us)) => println!(
                    "\x1b[32m[link]\x1b[0m PONG from '{}' ({}.{} ms): {}",
                    f.topic,
                    rtt_us / 1000,
                    (rtt_us % 1000) / 100,
                    f.payload
                ),
                Err(e) => println!("\x1b[31m[link] Error:\x1b[0m {}", e),
            }
        }
        "cmd" => {
            let mut it = arg.splitn(2, char::is_whitespace);
            let (Some(target), Some(remote_cmd)) = (it.next(), it.next()) else {
                println!("Usage: link cmd <node_id|*> <info|uptime|mem|gpio ...|adc ...>");
                return;
            };
            uart::set_foreground_busy(true);
            let res = link::send_cmd(target, remote_cmd.trim(), 2000, Some(uart::foreground_cancel_flag()));
            uart::set_foreground_busy(false);
            match res {
                Ok(f) => println!("\x1b[32m[link resp]\x1b[0m {} => {}", f.topic, f.payload),
                Err(e) => println!("\x1b[31m[link] Error:\x1b[0m {}", e),
            }
        }
        "send" => {
            let mut it = arg.splitn(2, char::is_whitespace);
            let (Some(topic), Some(payload)) = (it.next(), it.next()) else {
                println!("Usage: link send <topic> <payload>");
                return;
            };
            match link::send_data(topic, payload.trim()) {
                Ok(seq) => println!("\x1b[32m[link]\x1b[0m Sent DATA seq={} ({} => {})", seq, topic, payload.trim()),
                Err(e) => println!("\x1b[31m[link] Error:\x1b[0m {}", e),
            }
        }
        "telemetry" | "tele" => {
            let mut it = arg.splitn(2, char::is_whitespace);
            let (Some(topic), Some(payload)) = (it.next(), it.next()) else {
                println!("Usage: link telemetry <src> <payload>");
                return;
            };
            match link::send_telemetry(topic, payload.trim()) {
                Ok(seq) => println!("\x1b[32m[link]\x1b[0m Sent TELEMETRY seq={} ({})", seq, topic),
                Err(e) => println!("\x1b[31m[link] Error:\x1b[0m {}", e),
            }
        }
        "recv" => {
            let timeout_ms: u64 = arg.parse().unwrap_or(2000);
            uart::set_foreground_busy(true);
            let res = link::recv_frame(timeout_ms, Some(uart::foreground_cancel_flag()));
            uart::set_foreground_busy(false);
            match res {
                Ok(Some(f)) => println!(
                    "\x1b[32m[link rx]\x1b[0m kind={} seq={} {} => {}",
                    f.kind, f.seq, f.topic, f.payload
                ),
                Ok(None) => println!("[link] (timeout, no frame)"),
                Err(e) => println!("\x1b[31m[link] Error:\x1b[0m {}", e),
            }
        }
        _ => println!(
            "Usage: link status | on [baud] | off | serve [spool|stop] | ping [node] | cmd <node> <cmd> | send <topic> <msg> | telemetry <src> <msg> | recv [ms]"
        ),
    }
}

