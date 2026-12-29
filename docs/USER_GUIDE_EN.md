# Moly OS v1.5.0 User Guide

> **Cross-Architecture Bare-Metal Preemptive IoT OS · `MolyLink` 3-ISA Cluster · Dual-Slot A/B Kernel OTA · BLE GATT NUS · Pure-Rust TLS 1.3 · `MolyFS v2` + `logbuf` · Wasm32 `.mapp` & `moly-cli` · Moly Studio v1.5.0**
>
> **Version**: `v1.5.0` | **Author**: `kaimi-xing` | **Language**: [中文](USER_GUIDE_ZH.md) / English | **Developer & Porting Docs**: [Developer Guide (EN)](DEVELOPER_GUIDE_EN.md) / [开发者文档（中文）](DEVELOPER_GUIDE_ZH.md)

---

## Table of Contents

1. [Overview & Core Philosophy](#1-overview--core-philosophy)
2. [Supported Hardware & Prerequisites](#2-supported-hardware--prerequisites)
3. [5-Minute Quick Start](#3-5-minute-quick-start)
4. [Moly Studio v1.0.0 Workbench Guide](#4-moly-studio-v100-workbench-guide)
5. [Complete `moly>` Shell Command Reference](#5-complete-moly-shell-command-reference)
6. [`repl>` & `.moly` Scripting Language Guide](#6-repl--moly-scripting-language-guide)
7. [End-to-End IoT Recipes](#7-end-to-end-iot-recipes)
8. [Hardware Safety Guards, Flash Layout & Troubleshooting FAQ](#8-hardware-safety-guards-flash-layout--troubleshooting-faq)

---

## 1. Overview & Core Philosophy

**Moly OS** is a lightweight, bare-metal preemptive real-time operating system built for microcontrollers and IoT edge nodes. It bridges the gap between **compiled hard-real-time determinism** and **interactive zero-reflash productivity**:

- **Hard-Real-Time Preemptive Kernel**: 1000 Hz hardware-timer preemption, 5 priority levels + 5 ms round-robin time-slicing, zero GC pauses, and verified 0-byte leak cooperative task reaping.
- **Live `repl>` Hardware Stream Mode**: Interactively test GPIO, PWM, I2C, SPI, ADC, UART1, Wi-Fi, MQTT, and BLE straight over serial — with multi-line paste, concurrent background `spawn`, and millisecond `Ctrl+C` interruption.
- **Flash Once, Develop Wirelessly (`MolyFS v2` + LAN OTA)**: Flash the kernel binary once; afterwards upload `.moly` or `.mapp` programs (up to `65,408 B`) to the `1,024 KiB` copy-on-write on-chip `MolyFS v2` over serial, or push updates cable-free over Wi-Fi via **📡 LAN OTA**.
- **Native Single-Chip Wireless Stack (ESP32-C3)**: Zero FreeRTOS and zero ESP-IDF — Moly OS's own scheduler directly drives 2.4 GHz Wi-Fi (WPA2/WPA3), `smoltcp` TCP/IP (DHCPv4/DNS/UDP/HTTP/1.1), SNTP, MQTT 3.1.1, and BLE 5.0 scanning.
- **Cross-Architecture `HAL v1` Portability**: Proven across **4 chips and 3 CPU ISAs** (`ESP32-C3` RV32IMC, `QEMU virt` RV32IMC, `ARM Cortex-M3` Thumb-2, and 64-bit `SiFive Freedom U540` RV64IMAC) with automatic graceful degradation for unsupported peripherals.

---

## 2. Supported Hardware & Prerequisites

### 2.1 Supported Boards

| Target Board | CPU Architecture | Execution Mode | Capabilities |
| :--- | :--- | :--- | :--- |
| **Seeed Studio XIAO ESP32-C3** (Flagship) | 32-bit RISC-V (`RV32IMC`, 160 MHz) | **Real USB-C Silicon** / QEMU / Wokwi | All 11 HAL v1 caps: Wi-Fi, MQTT, BLE 5.0, SNTP, GPIO+EXTI, SPI2, I2C0, LEDC PWM, ADC1, UART1, TIMG0 WDT, Flash KV, `MolyFS` |
| **Generic ESP32-C3 Boards** (DevKitM-1, etc.) | 32-bit RISC-V (`RV32IMC`, 160 MHz) | **Real Silicon** / QEMU | Full parity (dual console over UART0 + native USB-JTAG) |
| **QEMU RISC-V 32 `virt`** | 32-bit RISC-V (`RV32IMC`) | Local WSL2 QEMU | Core 13 hooks (1000 Hz scheduler, heap, IPC, REPL, JSON, JSONL `evt`) |
| **ARM V2M-MPS2 AN385** | 32-bit ARM Cortex-M3 (`Thumb-2`, 25 MHz) | Local WSL2 QEMU | Core 13 hooks (SysTick + PendSV + CMSDK UART0 + full REPL/scheduler) |
| **SiFive Freedom U540** | 64-bit RISC-V (`RV64IMAC`, 1 GHz) | Local WSL2 QEMU | Core 13 hooks + **real 16-pin SiFive GPIO0 driver** |

### 2.2 Seeed Studio XIAO ESP32-C3 Pinout Quick Reference

> **Important**: XIAO ESP32-C3 uses an **external 2.4 GHz snap-on antenna**. Make sure the included IPEX antenna is firmly snapped onto the board before using Wi-Fi or BLE.

| Silk Label | ESP32-C3 GPIO | Recommended Use / Alternate Functions |
| :--- | :--- | :--- |
| `D0` | `GPIO2` | GPIO / EXTI / **ADC1_CH2** / Analog or IR sensor |
| `D1` | `GPIO3` | GPIO / EXTI / **ADC1_CH3** / Potentiometer |
| `D2` | `GPIO4` | GPIO / EXTI / **ADC1_CH4** / PWM / LED |
| `D3` | `GPIO5` | GPIO / EXTI / PWM (e.g., SG90 servo) |
| `D4` | `GPIO6` | **I2C0 SDA** (default) / GPIO / SPI |
| `D5` | `GPIO7` | **I2C0 SCL** (default) / GPIO / SPI |
| `D6` | `GPIO21` | `UART0 TX` / GPIO |
| `D7` | `GPIO20` | `UART0 RX` / GPIO |
| `D8` | `GPIO8` | GPIO / LED / SPI SCK (boot strapping pin — do not hold LOW at reset) |
| `D9` | `GPIO9` | GPIO / EXTI Button (pull-up, active-LOW; Boot button) |
| `D10` | `GPIO10` | GPIO / LED / SPI MOSI |

### 2.3 Host PC Requirements

- **Python 3.10+** (with `pip`) to run **Moly Studio v1.0.0**.
- A **data-capable** USB-C cable (charge-only cables will not expose a COM/TTY serial port).
- *(Optional)* WSL2 Ubuntu + QEMU emulators for local 4-board simulation (see the Developer Guide).

---

## 3. 5-Minute Quick Start

### Step 1: Install Dependencies & Launch Moly Studio

```powershell
# 1. Install dependencies (first time only)
pip install -r tools/moly-studio/requirements.txt

# 2. Launch Moly Studio (on Windows you can also double-click moly-studio.bat)
python tools/moly-studio/server.py
```

Open **`http://127.0.0.1:8765`** in your browser (use the top-right **`中 / 日 / EN`** switcher for instant trilingual UI).

### Step 2: Flash Moly OS v1.0.0 Kernel (One-Time Setup)

1. Plug your ESP32-C3 board into your PC via USB-C.
2. Under **1. Device Connection -> Hardware COM**, click **↻** and pick the starred **`ESP32-C3 Native USB-JTAG`** port.
3. Under **2. Kernel Firmware Flash**, select `moly-esp32c3-flash.bin`, keep **Auto-connect after flash** checked, and leave **Full chip erase** unchecked if you want to preserve existing KV & `MolyFS` files.
4. Click **⚡ Flash to ESP32-C3**. In ~15 seconds the progress bar turns green (**`✓ Done`**), the terminal reconnects to `moly>`, and the top status bar auto-detects **`ESP32-C3 · HAL v1.0`**.

### Step 3: Verify Health

```text
info
mem test
ps
```

Seeing `Moly OS v1.0.0`, `HAL ABI : v1.0`, and `[mem] PASS: zero leak & complete coalescing!` confirms your board is ready.

---

## 4. Moly Studio v1.0.0 Workbench Guide

### 4.1 Layout & Controls

- **Collapsible Sidebar**: Click **`◧`** or press **`Ctrl+B`** to maximize terminal and editor space.
- **Resizable Split Panes**: Drag any divider (sidebar, terminal/editor height, explorer/editor width); **double-click** any divider to reset proportions.
- **Multi-Line Paste**: Paste multi-line `moly>` or `repl>` snippets straight into the command input — Moly Studio paces lines sequentially without dropping characters.
- **Instant Abort**: Click **`Ctrl+C`** anytime to immediately break out of foreground loops.

### 4.2 Multi-Board Local QEMU Hot-Switching

Under **1. Device Connection -> Local QEMU**:
1. Pick any of the 4 verified boards (`ESP32-C3`, `QEMU RISC-V 32 virt`, `ARM V2M-MPS2 AN385`, `SiFive Freedom U540`).
2. Click **Start & Connect QEMU**. Switching to another board requires no manual stop — simply change the dropdown and click **Start & Connect QEMU** again to hot-switch cleanly.
3. Moly Studio automatically probes the board's **`HAL v1` capability mask** and dims unsupported peripheral quick-chips.

### 4.3 `MolyFS` Explorer & Live Task Control

- **Files Tab**: Browse all files in `1,024 KiB` on-chip `MolyFS v2` (`64 × 16 KiB` contiguous multi-slot extents, `65,408 B` max per file). Click a filename to edit, toggle boot **AUTO**, **Run**, **Pause**, **Stop**, or **Delete**.
- **Tasks Tab**: Inspect live kernel (`SYS`-protected) and user tasks with CPU ms, stack high-water mark, pause/resume/kill, or **■ Stop All**.
- **Code Editor**:
  - Includes 9 ready-to-run `.moly` templates (8-peripheral combo, LEDs, IR-to-servo, DHT20 monitor, fault-tolerant CSV logger, Wi-Fi cloud uploader, MQTT bidirectional control).
  - **⬆ Upload**: CRC32-verified upload to Flash (~76 ms).
  - **▶ Upload & Run**: Write to Flash and spawn concurrently in the background.
  - **📡 LAN OTA**: Stage the file on Moly Studio's built-in LAN HTTP server (`http://<LAN-IP>:8765/ota/<file>`) and push it to the board wirelessly over Wi-Fi.
  - **Temp Run**: Stream directly into `repl>` without touching Flash.

### 4.4 Visual Wireless Console (Wi-Fi / One-Click KV / NTP / BLE 5.0 / MQTT)

Open the **Wireless** tab (available on wireless-capable boards such as real ESP32-C3 silicon):

1. **Wi-Fi Provisioning & Saved-KV Reconnect**:
   - Click **Scan** to discover 2.4 GHz APs sorted by RSSI, then click a row to prefill SSID.
   - Enter your password in the masked field (sent over silent RPC — **passwords never appear in terminal logs**), tick **Save KV**, and click **Connect**.
   - **Reconnect anytime with zero typing**: Click **Use KV** (or type `wifi connect` in the terminal) to load `wifi_ssid` / `wifi_pass` directly from Flash KV!
2. **NTP Sync**: Click **NTP Sync** once connected to synchronize real Unix epoch time via `pool.ntp.org`.
3. **BLE 5.0 Radar**: Click **BLE Scan**. Moly Studio automatically switches the shared 2.4 GHz radio from Wi-Fi to BLE, scans for 3 seconds, and displays discovered peripherals with RSSI bars, MAC addresses, and names. Click **Use KV** afterward to hop right back onto Wi-Fi.
4. **MQTT 3.1.1 Console**: Enter your broker host, port, and optional credentials, click **Connect**, and use **Pub / Sub / Recv** directly from the panel.

### 4.5 Live JSONL Telemetry Chart

Open the **Chart** tab:
- Whenever your board emits JSONL telemetry via `evt::emit` or `evt::kv` (e.g., `evt::kv("dht20", "temp_c", 22.5, "rh_pct", 45.2)`), Moly Studio automatically plots multi-series real-time waveforms on a zero-dependency HTML5 Canvas and supports **Pause**, **Clear**, and one-click **CSV** export.

### 4.6 GitHub OTA Firmware Check

Under **3. GitHub Updates** (pointing to `kaimi-xing/MolyOS`), click **Check** to query the latest official GitHub Release and download `.bin` firmware directly into the local flash dropdown.

---

## 5. Complete `moly>` Shell Command Reference

> **Tip**: Chain multiple commands on one line with `;`, e.g. `color on; info; ps`.

### 5.1 System, Scheduler & Memory

| Command | Description | Example |
| :--- | :--- | :--- |
| `help` | Print concise command reference | `help` |
| `info` | Display OS version, HAL v1 ABI, capabilities, CPU clock, heap, and tick stats | `info` |
| `ps` | List all tasks with ID, priority, state, CPU ms, switches, and stack HWM | `ps` |
| `run <app\|file.moly> [args]` | Spawn built-in diagnostic app (`beacon`/`stress`/`pipe`) or `.moly` script | `run beacon 150 3; run stress` |
| `pause <id\|name>` / `resume <id\|name>` | Suspend / resume a user task | `pause 4` |
| `kill <id>` | Cooperatively terminate a user task and reclaim its stack (kernel tasks protected) | `kill 4` |
| `mem` / `mem test` | Show heap stats / run allocation, fragmentation & coalescing zero-leak test | `mem test` |
| `time` / `time sync [ntp_host]` | Show uptime & Unix epoch / synchronize clock over SNTP (`pool.ntp.org`) | `time sync` |
| `wdt status\|on <ms>\|feed\|off` | Hardware watchdog control (`1000..60000 ms`) | `wdt on 10000` |
| `power status\|sleep <ms>\|deep <ms>` | Hardware power management: reset cause, clock-scaled WFI light sleep (USB-safe), RTC deep sleep | `power sleep 2000` |
| `color on\|off` | Toggle ANSI color escape codes (off by default for clean plain-text logs) | `color on` |
| `clear` / `echo <text>` / `calc <expr>` | Clear terminal / echo / fixed-point calculator | `calc (0.1+0.2)*100-5` |
| `rand` / `reboot` | Hardware 32-bit random number / trigger hardware system reset | `reboot` |

### 5.2 `MolyFS` On-Chip File System & Wireless OTA

| Command | Description | Example |
| :--- | :--- | :--- |
| `ls` / `fs ls [--raw]` | List files in `MolyFS` with size, type, autorun flag, and CRC32 | `ls` |
| `cat <file>` | Print file contents | `cat led_blink.moly` |
| `write <file> <text>` / `append <file> <text>` | Atomic copy-on-write overwrite / append | `append log.csv 22.5,45.0` |
| `cp <src> <dst>` / `mv <old> <new>` / `rm <file>` | Copy / rename / delete file | `rm old.moly` |
| `fs auto <file> on\|off` | Enable or disable boot autorun for a `.moly` file | `fs auto net_boot.moly on` |
| `fs fetch <http://...> <file> [auto]` | Pull a file over HTTP into `MolyFS` with CRC32 persistence | `fs fetch http://192.168.1.5:8765/ota/app.moly app.moly` |
| `fs format` | Erase the entire `MolyFS` partition | `fs format` |

### 5.3 Persistent Flash KV Store

| Command | Description | Example |
| :--- | :--- | :--- |
| `kv list` | List all persisted key-value pairs | `kv list` |
| `kv set <key> <value>` | Save key-value pair to Flash NVS with CRC32 | `kv set node_id lab-01` |
| `kv get <key>` / `kv del <key>` / `kv clear` | Read / delete key / wipe KV store | `kv get node_id` |

### 5.4 Wireless, MQTT, BLE & Structured Events

| Command | Description | Example |
| :--- | :--- | :--- |
| `wifi on\|off\|status\|scan` | Control 2.4 GHz radio, inspect IP/RSSI, or scan APs | `wifi scan` |
| `wifi save <ssid> [password]` | Save Wi-Fi credentials directly to Flash KV (`wifi_ssid` / `wifi_pass`) | `wifi save MyAP MyPass` |
| `wifi connect [<ssid> [password]]` | Connect to Wi-Fi; **omit arguments to auto-load credentials from Flash KV!** | `wifi connect` |
| `wifi disconnect` | Disconnect from current AP | `wifi disconnect` |
| `net udp <ip> <port> <msg>` | Transmit a UDP datagram | `net udp 192.168.1.10 9000 hello` |
| `net http get <url>` | Perform HTTP/1.1 GET | `net http get http://httpbin.org/ip` |
| `net http post <url> <body>` | Perform HTTP/1.1 POST | `net http post http://httpbin.org/post {"ok":1}` |
| `mqtt connect <host> [port] [id] [user] [pass]` | Connect to an MQTT 3.1.1 broker with automatic keepalive | `mqtt connect 192.168.1.10 1883 node1` |
| `mqtt pub <topic> <payload>` / `mqtt sub <topic>` | Publish / subscribe | `mqtt pub moly/temp 23.4` |
| `mqtt recv [timeout_ms]` / `mqtt status` / `mqtt close` | Receive queued message / inspect status / disconnect | `mqtt recv 5000` |
| `ble scan [duration_ms]` | Active BLE 5.0 scan (turn Wi-Fi off first; Studio switches automatically) | `ble scan 3000` |
| `ble adv start <name> [ms] [mfg_hex]` | Start BLE 5.0 discoverable beacon advertising (visible to phones & BLE scanners) | `ble adv start MolyBeacon 200` |
| `ble adv stop` / `ble status` | Stop BLE advertising and release 2.4 GHz radio / query BLE status | `ble adv stop` |
| `json <path> <json_str>` | Query nested JSON object or array path | `json a.b[0] {"a":{"b":[42]}}` |
| `evt <topic> <val>` | Emit microsecond + epoch JSONL telemetry record | `evt temp 23.5` |

### 5.5 Industrial Peripherals & IPC

| Command | Description | Example |
| :--- | :--- | :--- |
| `gpio mode <pin> in\|out\|pu\|pd` | Configure GPIO pin direction and pull resistor | `gpio mode 4 out` |
| `gpio set <pin> 0\|1` / `get <pin>` / `toggle <pin>` | Write / read / toggle pin logic level | `gpio set 4 1` |
| `gpio irq <pin> rising\|falling\|any\|off` / `gpio status` | Arm hardware EXTI edge interrupt / view active pin telemetry | `gpio irq 9 falling` |
| `pwm setup <ch> <pin> <freq>` / `duty <ch> <0..1000>` / `servo <ch> <0..180>` / `off <ch>` | 6-channel LEDC PWM and 50 Hz servo angle control | `pwm setup 0 5 50; pwm servo 0 90` |
| `i2c on <sda> <scl> [freq]` / `scan` / `write` / `read` / `wr` / `off` | I2C0 master bus scan and transfers | `i2c on 6 7 100000; i2c scan` |
| `spi on <sck> <mosi> <miso> [cs] [freq] [mode]` / `xfer <hex>` / `loopback on\|off` / `off` | Hardware SPI2 full-duplex master and internal loopback | `spi on 8 10 9 - 1000000 0` |
| `adc read <pin>` / `adc mv <pin>` | Hardware zero-calibrated 12-bit ADC1 (`GPIO0..4`) | `adc mv 3` |
| `uart1 on <baud> [tx] [rx]` / `send` / `sendhex` / `recv` / `recvhex` / `loopback` / `off` | Auxiliary UART1 for external modules (GPS/Modbus/radar) | `uart1 on 9600 21 20` |
| `ipc send <topic> <msg>` / `ipc status` | Post to named blocking IPC channel / inspect queue stats | `ipc send alerts ok` |

---

## 6. `repl>` & `.moly` Scripting Language Guide

Type `repl` at `moly>` to enter the **Rust-Lite interactive hardware engine** (type `exit` to return while background `spawn` tasks keep running). Files stored in `MolyFS` (`.moly`) use the exact same language.

### 6.1 Core Language Features

```rust
// 1. Variables, arithmetic, bitwise ops & native UTF-8 strings
let a = 0x1A
let b = (a << 2) | 0x03
let label = "Sensor value: " + str(b)

// 2. Functions & return
fn clamp(v, lo, hi) {
    if v < lo { return lo }
    if v > hi { return hi }
    return v
}

// 3. Control flow (if/else, for, while, loop, break, continue)
for i in 0..5 {
    print("step", i)
    time::sleep(100)
}

// 4. Fault isolation with try/catch
try {
    let raw = i2c::write_read(0x38, "AC 33 00", 6)
    print("byte1:", hex::byte(raw, 1))
} catch e {
    print("[warn] sensor error:", e)
}

// 5. Module reuse from MolyFS
import("my_driver.moly")

// 6. True preemptive background tasks
let tid = spawn("blink", {
    gpio::mode(8, out)
    loop {
        gpio::toggle(8)
        time::sleep(500)
    }
})
```

### 6.2 Built-in Namespaces Summary

| Namespace | Functions |
| :--- | :--- |
| **Global** | `print(...)`, `str(x)`, `len(s)`, `hex::byte(hex_str, idx)`, `import("file.moly")`, `spawn("name", { ... })` |
| **`gpio::`** | `mode`, `set`, `get`, `toggle`, `irq_on`, `irq_off`, `irq_count`, `wait_edge(pin, edge, timeout_ms)` |
| **`pwm::`** | `setup(ch, pin, freq_hz)`, `duty(ch, 0..1000)`, `servo(ch, 0..180)`, `off(ch)` |
| **`i2c::`** | `on(sda, scl[, freq_hz])`, `off()`, `scan()`, `write(addr, hex)`, `read(addr, n)`, `write_read(addr, hex, n)` |
| **`spi::`** | `on(sck, mosi, miso[, cs, freq_hz, mode])`, `off()`, `loopback(bool)`, `xfer(hex)` |
| **`adc::`** | `read_raw(pin)`, `read_mv(pin)` |
| **`uart1::`** | `on(baud[, tx, rx])`, `off()`, `loopback(bool)`, `send(s)`, `send_hex(hex)`, `recv([ms])`, `recv_hex([ms])` |
| **`wifi::`** | `on()`, `off()`, `scan()`, `connect()` (**0-arg auto-loads KV!**), `connect(ssid, pass[, timeout_ms])`, `ensure([retries])` (**auto-reconnect guard**), `disconnect()`, `status()`, `ip()`, `rssi()` |
| **`net::`** | `udp_send(ip, port, msg)`, `http_get(url[, timeout_ms])` (**`http://` & `https://` TLS 1.3**), `http_post(url, body[, timeout_ms])`, `http_status()` |
| **`mqtt::`** | `connect([mqtts://]host[, port, id, user, pass])` (**TCP 1883 or TLS 1.3 8883**), `pub(topic, payload[, retain])`, `sub(topic)`, `recv([ms])`, `last_topic()`, `connected()`, `close()` |
| **`ble::`** | `scan([duration_ms])`, `scan_csv([ms])`, `adv_start(name[, interval_ms, mfg_hex])`, `adv_stop()`, `adv_status()` |
| **`power::`** | `status()`, `sleep(ms)`, `deep_sleep(ms)` |
| **`json::`** | `get(doc, path)`, `has(doc, path)` |
| **`evt::`** | `emit(topic, val)`, `kv(topic, k1, v1[, k2, v2, ...])` |
| **`fs::`** | `ls`, `exists`, `size`, `read`, `write`, `append`, `cp`, `mv`, `rm`, `auto`, `run`, `fetch(http(s)://url, name[, auto])` |
| **`logbuf::`** | `push(line[, file, max_bytes])`, `count([file])`, `peek([n, file])`, `pop([n, file])`, `clear([file])` (**persistent offline ring spool on MolyFS v2**) |
| **`kv::`** | `set(k, v)`, `get(k)`, `del(k)` |
| **`ipc::`** | `send(topic, msg)`, `recv(topic[, timeout_ms])` |
| **`task::`** | `ps()`, `pause(id)`, `resume(id)`, `kill(id)`, `count()`, `yield()` |
| **`time::`** | `sleep(ms)`, `now_ms()`, `now_us()`, `sync([ntp_host])`, `epoch()`, `epoch_ms()` |
| **`sys::`** | `rand()`, `wdt_on(ms)`, `wdt_feed()`, `wdt_off()`, `reboot()` |

---

## 7. End-to-End IoT Recipes

### Recipe 1: Auto-Boot Wi-Fi + NTP Node (Set as `autorun`)

Save credentials once via `wifi save <SSID> <PASS>` (or Moly Studio **Save KV**), then upload `net_boot.moly` with **Autorun** checked:

```rust
try {
    let ip = wifi::connect()
    print("[boot] Wi-Fi ready:", ip)
    let ts = time::sync()
    print("[boot] NTP epoch:", ts)
} catch e {
    print("[boot] offline mode:", e)
}
```

### Recipe 2: DHT20 Sensor -> Live Moly Studio Chart

Wire DHT20 to `SDA=D4 (GPIO6)`, `SCL=D5 (GPIO7)`, `3V3`, `GND`, then open Moly Studio's **Chart** tab:

```rust
i2c::on(6, 7, 100000)
time::sleep(100)
loop {
    try {
        i2c::write(0x38, "AC 33 00")
        time::sleep(85)
        let raw = i2c::read(0x38, 7)
        let b1 = hex::byte(raw, 1); let b2 = hex::byte(raw, 2)
        let b3 = hex::byte(raw, 3); let b4 = hex::byte(raw, 4); let b5 = hex::byte(raw, 5)
        let s_rh = (b1 << 12) | (b2 << 4) | (b3 >> 4)
        let s_t  = ((b3 & 0x0F) << 16) | (b4 << 8) | b5
        let rh10 = (s_rh * 1000) / 1048576
        let t10  = (s_t * 2000) / 1048576 - 500
        let t_s  = str(t10 / 10) + "." + str(t10 % 10)
        let h_s  = str(rh10 / 10) + "." + str(rh10 % 10)
        evt::kv("dht20", "temp_c", t_s, "rh_pct", h_s)
    } catch e {
        print("[dht20] retry:", e)
    }
    time::sleep(2000)
}
```

### Recipe 3: Watchdog-Guarded Bidirectional MQTT Cloud Control

```rust
let broker = "YOUR_BROKER_HOST"
let port   = 1883
let user   = "YOUR_MQTT_USER"
let pass   = "YOUR_MQTT_PASS"

sys::wdt_on(30000)
wifi::connect()
gpio::mode(4, out)
pwm::setup(0, 5, 50)
mqtt::connect(broker, port, "moly-node-01", user, pass)
mqtt::sub("moly/node/cmd")
mqtt::pub("moly/node/status", "{\"online\":true}")

loop {
    sys::wdt_feed()
    try {
        let msg = mqtt::recv(5000)
        if len(msg) > 0 {
            if json::has(msg, "led")   { gpio::set(4, json::get(msg, "led")) }
            if json::has(msg, "servo") { pwm::servo(0, json::get(msg, "servo")) }
            mqtt::pub("moly/node/ack", "{\"ok\":true}")
        }
    } catch e {
        print("[mqtt] err:", e)
        time::sleep(2000)
    }
}
```

---

## 7.5 🦀 Native Rust Sandbox Apps (`.mapp` / `moly-sdk` / `moly-cli`, Enhanced in `v1.4.0`)

Moly OS includes a zero-dependency pure `no_std` Rust **Wasm32 sandbox engine** (`crates/moly-core/src/mapp/`). Standard Rust apps written against `moly-sdk` compile into compact `.mapp` binaries (up to `64 KiB` in `MolyFS v2`) that run **unchanged across ESP32-C3, ARM Cortex-M3, RV32, and RV64** — now with runtime `board::caps()` self-organization (`GATEWAY` vs `WORKER`), direct inter-MCU `uart1`, blocking `ipc`, encrypted **`https://` / `mqtts://` (pure-Rust TLS 1.3)**, `wireless::wifi_ensure()`, and persistent offline **`logbuf`** store-and-forward spooling!

### Option A: One-Click Workflow in Moly Studio
1. Select **`🦀 hello.rs`**, **`🦀 dht20_rust.rs`**, **`🦀 mesh_node.rs`** (cross-chip self-organizing node), or **`🦀 field_node.rs`** (offline ring spool + HTTPS TLS 1.3 uploader) from the template dropdown.
2. Click **`🦀 Build & Run .mapp`**: Studio compiles via local/WSL2 `cargo`, commits to `MolyFS v2` on Flash boards, or streams directly into RAM via `mapp stream` on RAM-only chips.

### Option B: Multi-File Cargo Projects via `moly-cli` (`v1.3.0`)
```bash
python tools/moly-cli/moly.py new my-node
python tools/moly-cli/moly.py build my-node
python tools/moly-cli/moly.py push my-node --port COM9 --run
python tools/moly-cli/moly.py push my-node --ota --run
```

### `mapp` Shell Commands
- `mapp info <file.mapp>` — Inspect Wasm32 module sections, imports, and exports
- `mapp exec <file.mapp>` / `mapp run <file.mapp>` — Run foreground / background (`run <file.mapp>` and `fs auto <file.mapp> on` also work seamlessly)
- `mapp stream <name.mapp> [bg]` — Stream base64 `.mapp` straight into RAM and execute (works on every board, even without Flash)

---

## 8. Hardware Safety Guards, Flash Layout & Troubleshooting FAQ

### 8.1 ESP32-C3 Built-In Pin Guards

- **`GPIO12..17` (Internal SPI Flash bus)**: Rejected by GPIO, PWM, I2C, SPI, and UART1 drivers to prevent flash lockups.
- **`GPIO18..19` (Native USB-JTAG/Serial D-/D+)**: Protected from general GPIO reassignment so you cannot accidentally sever your USB console.
- **`ADC1` validation**: Strictly limited to true analog-capable pins `GPIO0..4`.

### 8.2 ESP32-C3 4 MiB Flash Partition Map

| Offset | Size | Purpose |
| :--- | :--- | :--- |
| `0x0000_0000` | `36 KiB` | Bootloader + partition table (`boards/esp32c3/partitions.csv`) |
| `0x0000_9000` | `24 KiB` | **Flash KV** (`nvs`, CRC32 persistent key-value store, preserved across upgrades) |
| `0x0000_F000` | `8 KiB` | **`otadata`** (2 × 4 KiB ping-pong ESP-IDF slot selector with CRC32) |
| `0x0002_0000` | `1,472 KiB` | **`ota_0` Kernel Slot A** (`v1.5.0` full build occupies `~948 KiB`) |
| `0x0019_0000` | `1,472 KiB` | **`ota_1` Kernel Slot B** (Dual-Slot A/B wireless OTA target & rollback slot) |
| `0x0030_0000` | `1,024 KiB` | **`MolyFS v2`** (`64 × 16 KiB` contiguous multi-slot COW extents, up to `65,408 B`/file) |

### 8.3 Troubleshooting FAQ

1. **No COM port appears when plugging in ESP32-C3?**
   - Verify your USB-C cable carries data lines. If firmware is stuck, hold `BOOT (GPIO9)` while tapping `RESET` to enter ROM download mode.
2. **Wi-Fi scan finds nothing or weak signal?**
   - Ensure the external 2.4 GHz IPEX antenna is snapped on. ESP32-C3 supports **2.4 GHz only** (not 5 GHz).
3. **ARM Cortex-M3 or QEMU reports `Wi-Fi unsupported on this board`?**
   - Expected `HAL v1` graceful degradation: ARM `MPS2-AN385` has no RF hardware, and QEMU does not emulate 2.4 GHz Wi-Fi/BLE waves. Use real ESP32-C3 silicon for wireless testing.
4. **An `autorun` script misbehaves on boot?**
   - Send `Ctrl+C`, run `ps` → `kill <id>`, and disable via `fs auto <file> off`. As a last resort, re-flash with **Full chip erase** checked.
5. **Wi-Fi disconnects after running BLE scan?**
   - ESP32-C3 shares one 2.4 GHz baseband between Wi-Fi and BLE. Click **Use KV** (or run `wifi connect`) after scanning BLE to restore Wi-Fi immediately.
