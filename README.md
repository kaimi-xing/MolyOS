# Moly OS

> **A lightweight bare-metal preemptive IoT operating system for ESP32-C3 (RISC-V) — featuring a 1000 Hz scheduler, on-chip `MolyFS`, a live Rust-Lite hardware REPL, and the trilingual Moly Studio workbench.**
>
> 专为 **ESP32-C3 (RISC-V)** 打造的轻量级抢占式物联网操作系统（Author: **kaimi-xing**）。目标是在单片机上同时拥有**编译型硬实时多任务性能**与**串口即敲即测、0.1 秒热上传运行**的极致开发体验，彻底告别脚本固件的单线程卡顿与传统开发的反复烧录之痛。
>
> *说明：本公开仓库提供预编译固件（`.bin`）、配套桌面工作台 **Moly Studio** 与 Wokwi 仿真配置；OS 内核源码暂不公开。*

[![Version](https://img.shields.io/badge/version-v0.5.1-blue.svg)](https://github.com/kaimi-xing/MolyOS/releases)
[![Target](https://img.shields.io/badge/Target-ESP32--C3%20(RISC--V)-red.svg)](https://www.espressif.com/)
[![Workbench](https://img.shields.io/badge/Moly%20Studio-中%20%7C%20日%20%7C%20EN-cyan.svg)](https://github.com/kaimi-xing/MolyOS)

---

## 为什么做 Moly OS？

在单片机物联网开发中，常见方案往往陷入两难：
- **MicroPython 等脚本固件**：交互方便，但多任务切换卡顿、单线程容易阻塞、GC 停顿明显、并发实时性差。
- **传统裸机 C / RTOS**：性能强，但每次改一个引脚电平、测一个舵机角度或调一次传感器参数，都要重新编译、烧录、重启。

**Moly OS 的设计理念：**
1. **底层硬实时抢占内核**：1000 Hz 硬件定时抢占调度、无 GC 停顿、0 字节任务回收泄漏，完整内核 + 全套外设 + 片上文件系统 + REPL 仅占 **~217 KiB Flash（4 MiB 的 5.28%）**，冷启动仅 **125 ms**。
2. **现场调试用 `repl>` 硬件流模式**：串口即敲即跑，支持整块多行粘贴、`spawn` 后台并发任务与 `Ctrl+C` 瞬时打断。
3. **日常开发用 `MolyFS` 热上传**：通过 Moly Studio **~0.1 秒**把 `.moly` 程序写入片上 Flash 并直接后台运行，支持多文件开机自启与一键暂停/恢复/停止，**写用户程序无需重烧系统固件**。

---

## 核心特性与实机基准（v0.5.1）

| 模块 | 能力说明 |
| :--- | :--- |
| **抢占式多任务内核** | 1000 Hz 硬件定时抢占 + 优先级调度 + 5 ms 同级轮转 + 栈高水位监测 + 协作式零泄漏任务销毁 |
| **片上文件系统 (`MolyFS`)** | `512 KiB` SPI Flash（32 × 16 KiB 写时复制防断电槽位 + CRC32），支持完整增删改查、串口 76 ms 热上传/下载与多文件开机自启 |
| **断电持久存储 (Flash KV)** | 独立 `24 KiB` NVS 分区 + CRC32 校验，`reboot` 或断电重启不丢配置 |
| **Rust-Lite 硬件引擎** | 支持 `fn`、`return`、`try/catch` 异常隔离、`import("lib.moly")` 模块复用、位运算 (`& \| ^ << >> ~`)、`hex::byte()`、`str()/len()`、原生 UTF-8 字符串（中/日/英）与后台并发 `spawn` |
| **双通道免驱动控制台** | **UART0 + ESP32-C3 原生 USB-Serial/JTAG** 双路镜像与中断接收，一根 USB-C 线即插即用（适配 Seeed Studio XIAO ESP32-C3、DevKitM-1、Wokwi、QEMU） |
| **安全 GPIO 子系统** | 自动拦截 SPI Flash (`12..17`)、原生 USB (`18..19`)、UART0 (`20..21`) 等危险引脚，内置电平与翻转计数追踪 |
| **6 通道硬件 PWM (LEDC)** | 1 Hz ～ 40 kHz 自由配频 + 50 Hz 舵机角度直控（`pwm::servo(ch, 0..180)`） |
| **硬件 I2C0 主机** | 开漏上拉引脚映射 + 总线一键扫描（`i2c::scan()`，内置常见传感器识别）+ 十六进制帧读写 |
| **12 位 SAR ADC1（硬件自校准）** | 支持 `GPIO0..4` 原始值与毫伏读数，内置 ESP32-C3 `REGI2C` 内部接 GND 零点二分自校准，精准覆盖 `0 ~ 3100 mV` |
| **第二硬件串口 (`UART1`)** | 独立引脚映射，支持文本与 HEX 原始帧收发（适合外接 RFID 读卡器、GPS、LoRa 等串口模块） |
| **阻塞式 IPC 与硬件 RNG** | 命名消息队列零空转唤醒 + 硬件真随机数发生器 |

**Seeed Studio XIAO ESP32-C3 真机实测表现**：
- 冷启动到 `moly>` 就绪：**125 ms**
- USB-Serial/JTAG 串口往返延迟（RTT）：中位数 **1.02 ms**（100% CPU 满载压测下仅 **1.94 ms**）
- 100 ms 并发定时任务稳态抖动：**±1 ms**
- 连续多行突发粘贴（82 行 / 965 B）：**0 B 丢包**
- `MolyFS` 串口热上传（含 CRC32 写入 Flash）：**~76 ms**

---

## 仓库内容

```text
MolyOS/
├── build/
│   └── moly-esp32c3-flash.bin   # 预编译 4 MiB ESP32-C3 合并固件（含引导与分区表，直接烧录至 0x0）
├── tools/
│   └── moly-studio/             # Moly Studio 本地 Web 工作台（Python FastAPI + 深色三语 UI）
├── moly-studio.bat              # Windows 双击一键启动 Moly Studio
├── diagram.json                 # Wokwi 在线可视化仿真接线图
└── wokwi.toml                   # Wokwi 仿真配置文件
```

---

## 快速上手指南（Windows + ESP32-C3）

### 第一步：安装依赖并启动 Moly Studio
要求本机已安装 **Python 3.10+**（含 `pip`）：

```powershell
# 1. 安装串口、烧录与本地工作台依赖（仅首次需要）
pip install -r tools/moly-studio/requirements.txt

# 2. 启动工作台（也可直接双击根目录的 moly-studio.bat）
python tools/moly-studio/server.py
```

启动后浏览器会自动打开 **`http://127.0.0.1:8765`**（使用期间请保持弹出的黑色命令行窗口最小化在后台，勿关闭）。

### 第二步：首次烧录 Moly OS 内核固件
1. 用带数据传输功能的 USB-C 线连接开发板（如 **Seeed Studio XIAO ESP32-C3**）。
2. 在左侧 **「1. 设备连接」** 点击 **↻** 扫描端口，选择带 **`★`** 标记的 **`ESP32-C3 Native USB-JTAG`**（或对应 CP210x/CH340 端口）。
3. 在 **「2. 内核固件烧录」** 选择 `moly-esp32c3-flash.bin`，保持 **「烧录后自动连串口」** 勾选，点击 **「⚡ 一键烧录到 ESP32-C3」**。
4. 进度条走完变成绿色 **`✓ 已成功`** 后，终端会在约 1 秒内自动重连并出现 `moly>` 提示符。

> **烧录小贴士**：
> - 日常升级内核时**不要勾选“全片擦除”**，这样板载 Flash 里已保存的 `.moly` 程序、CSV 数据和 KV 配置会完整保留。
> - 如极少数情况无法自动进入下载模式，按住板子 `BOOT` 键 → 轻按一下 `RST` 键 → 松开 `BOOT` 键后再点烧录即可。

### 第三步：日常写程序（无需重烧固件！）
在 Moly Studio 底部代码编辑器中写好 `.moly` 代码（或从下拉框载入内置示例模板）：
- **⬆ 上传**：~0.1 秒写入片上 `MolyFS` Flash，断电不丢失；
- **▶ 上传并运行**：写入 Flash 并立即作为并发后台任务运行；
- **临时运行**：不写 Flash，自动进入 `repl>` 流模式逐行执行测试；
- **板载文件 / 运行任务**：左侧随时查看 Flash 里的文件（含程序与 `.csv` 日志）、一键开启 **开机自启**、或一键 **暂停 / 恢复 / 停止 / 全部停止** 运行中的用户任务。

### Moly Studio 实用快捷操作
- **三语即时切换**：右上角 **`中 | 日 | EN`** 一键切换界面语言（内核与终端系统消息保持统一英文，用户脚本原生支持 UTF-8 中/日/英输出）。
- **多行命令直接粘贴**：在底部命令输入框或终端黑框区域直接 `Ctrl+V` 粘贴多行指令，自动识别换行并按序逐行派发。
- **自由排版**：按 **`Ctrl+B`**（或左上角 `◧`）收起/展开侧边栏；三处分隔条均支持鼠标自由拖拽（自动记忆尺寸，双击恢复默认）。
- **在线更新固件**：左侧 **「3. GitHub 版本更新」** 点击 **「检查更新」** 即可拉取最新 Release 固件一键下载烧录。

---

## 命令与 API 速查手册

### 1. `moly>` Shell 常用命令

| 命令 | 说明 |
| :--- | :--- |
| `info` | 查看芯片型号、时钟、堆内存、抢占切换次数与串口状态 |
| `ps` | 查看所有任务 ID、优先级、状态、CPU 耗时与栈水位 (`used/max`) |
| `pause <id>` / `resume <id>` / `kill <id>` | 暂停、恢复或零泄漏销毁指定用户任务（内核任务受保护不可杀） |
| `mem test` | 执行堆分配与碎片合并零泄漏自检 |
| `ls` / `cat <file>` | 列出板载 `MolyFS` 文件 / 查看文本或 CSV 内容 |
| `write <file> <text>` / `append <file> <text>` | 创建、覆盖或追加写入文件 |
| `mv <old> <new>` / `cp <src> <dst>` / `rm <file>` | 重命名、复制或删除板载文件 |
| `run <file.moly>` | 将板载 `.moly` 程序拉起为并发后台任务 |
| `fs auto <file> on\|off` | 开启或关闭指定 `.moly` 文件的通电开机自启 |
| `kv set <k> <v>` / `kv get <k>` / `kv list` / `kv clear` | 读写断电持久 Flash KV 键值对 |
| `gpio status` | 查看当前已配置 GPIO 的模式、电平与累计翻转次数 |
| `color on` / `color off` | 开启或关闭终端 ANSI 彩色输出 |
| `repl` / `exit` | 进入或退出 Rust-Lite 硬件流模式（后台任务保持运行） |
| `reboot` | 触发真实硬件软复位 |

### 2. `repl>` Rust-Lite 语法与外设命名空间

- **基础语法**：`let x = 1`、`fn add(a, b) { return a + b }`、`if / else`、`for i in 0..10 { ... }`、`while`、`loop`、`break`、`try { ... } catch err { ... }`、`import("lib.moly")`
- **运算与工具**：`+ - * / %`、位运算 `& | ^ << >> ~`、比较与逻辑 `== != < <= > >= && || !`、`str(v)`、`len(s)`、`hex::byte(hex_str, idx)`、`hex::len(hex_str)`、`print(...)`、`vars`

| 命名空间 | 常用接口 |
| :--- | :--- |
| **GPIO** | `gpio::mode(pin, out\|in\|pu\|pd)`、`gpio::set(pin, 0\|1)`、`gpio::get(pin)`、`gpio::toggle(pin)`、`gpio::status()` |
| **PWM / 舵机** | `pwm::setup(ch, pin, freq_hz)`、`pwm::duty(ch, pct)`、`pwm::servo(ch, 0..180)`、`pwm::off(ch)` |
| **I2C0** | `i2c::on(sda, scl, freq)`、`i2c::scan()`、`i2c::write(addr, "AC 33 00")`、`i2c::read(addr, n)`、`i2c::write_read(addr, "00", n)`、`i2c::off()` |
| **ADC1** | `adc::read_raw(pin)`、`adc::read_mv(pin)` *(支持 GPIO0..4，自动硬件校准 0~3100 mV)* |
| **UART1** | `uart1::on(baud, tx, rx)`、`uart1::send(str)`、`uart1::send_hex("55 AA")`、`uart1::recv()`、`uart1::recv_hex()`、`uart1::off()` |
| **文件系统** | `fs::ls()`、`fs::exists(f)`、`fs::size(f)`、`fs::read(f)`、`fs::write(f, s)`、`fs::append(f, s)`、`fs::cp(a, b)`、`fs::mv(a, b)`、`fs::rm(f)`、`fs::auto(f, true\|false)`、`fs::run(f)` |
| **任务 / IPC / KV** | `spawn("name", { ... })`、`task::ps()`、`task::pause/resume/kill(id)`、`ipc::send(ch, v)`、`ipc::recv(ch)`、`kv::set/get/del`、`time::sleep(ms)`、`time::now_ms()`、`time::now_us()`、`sys::rand()` |

---

## 实战示例

### 示例 1：在 `repl>` 中秒开多任务（不阻塞前台交互）
在 `repl>` 提示符下直接整段粘贴：

```rust
// 同时点亮多个 LED 并拉起 2 个不同频率的后台并发任务
gpio::mode(8, out)
gpio::mode(10, out)
spawn("fast_green", { loop { gpio::toggle(10); time::sleep(120) } })
spawn("slow_red",   { loop { gpio::toggle(8);  time::sleep(400) } })

// 后台闪烁的同时，前台依然即时响应传感器读取
adc::read_mv(3)
i2c::on(6, 7, 100000); i2c::scan()
```
*(若前台运行死循环，按 **`Ctrl+C`** 可瞬间中断，后台并发任务不受影响。)*

### 示例 2：带异常隔离的温湿度 CSV 记录仪（保存为 `dht20_logger.moly`）
通过 Moly Studio 点 **▶ 上传并运行**，芯片断线也能持续把真实数据存进片上 Flash：

```rust
if !fs::exists("temp_log.csv") {
    fs::write("temp_log.csv", "uptime_s,temp_c,hum_pct\n")
}
i2c::on(6, 7, 100000)
loop {
    try {
        i2c::write(0x38, "AC 33 00")
        time::sleep(100)
        let raw = i2c::read(0x38, 7)
        let b1 = hex::byte(raw, 1); let b2 = hex::byte(raw, 2)
        let b3 = hex::byte(raw, 3); let b4 = hex::byte(raw, 4); let b5 = hex::byte(raw, 5)
        let s_rh = (b1 << 12) | (b2 << 4) | (b3 >> 4)
        let s_t  = ((b3 & 0x0F) << 16) | (b4 << 8) | b5
        let rh10 = (s_rh * 1000) / 1048576
        let t10  = (s_t * 2000) / 1048576 - 500
        let row = str(time::now_ms() / 1000) + "," + str(t10 / 10) + "." + str(t10 % 10) + "," + str(rh10 / 10) + "." + str(rh10 % 10) + "\n"
        fs::append("temp_log.csv", row)
        print("[DHT20]", row)
    } catch err {
        print("[warn] sensor retry:", err)
    }
    time::sleep(5000)
}
```

---

## ESP32-C3 引脚安全速查（XIAO ESP32-C3）

| 引脚分组 | GPIO 编号 | 用途与说明 |
| :--- | :--- | :--- |
| **ADC1 模拟输入** | `GPIO2 (D0)`、`GPIO3 (D1)`、`GPIO4 (D2)` | 支持 12 位硬件自校准 ADC (`0 ~ 3100 mV`)，亦可作普通 GPIO/PWM |
| **通用 GPIO / PWM / I2C** | `GPIO5 (D3)`、`GPIO6 (D4)`、`GPIO7 (D5)`、`GPIO10 (D10)` | 任意映射为 LED、舵机 PWM、I2C SDA/SCL 或 UART1 |
| **Strapping 引脚** | `GPIO8 (D8)`、`GPIO9 (D9)` | 可正常接 LED 或按键（按键建议接 `GPIO9` + `pu` 上拉；复位/烧录瞬间勿按住 `D9`） |
| **系统保护禁区** | `GPIO12..17`、`GPIO18..19`、`GPIO20..21 (D7/D6)` | 分别为片内 SPI Flash、原生 USB-JTAG、UART0，**内核已自动拦截禁止误操作** |

---

## 无硬件在线体验（Wokwi 仿真）

没有实体开发板也可以在浏览器里完整体验 Moly OS：
1. 打开 [Wokwi ESP32-C3 新建项目](https://wokwi.com/projects/new/esp32-c3)。
2. 将本仓库的 `diagram.json` 内容粘贴覆盖左侧的 `diagram.json`。
3. 在编辑器中按 `F1`（或 `Ctrl+Shift+P`），输入并执行 **Upload Firmware and Start Simulation**，选择本仓库的 `build/moly-esp32c3-flash.bin` 即可实时运行与串口交互。

---

## 版本演进与路线图

- [x] **v0.1.0**：ESP32-C3 裸机启动、1000 Hz 抢占式内核、堆分配器、并发 Shell、Wokwi 验证
- [x] **v0.2.0**：Rust-Lite 硬件流模式 (`repl>`)、多行整块粘贴、自适应串口颜色过滤
- [x] **v0.3.0**：阻塞式 IPC、SPI Flash CRC32 持久化 (`kv`)、双串口 UART1、PWM/舵机、I2C、ADC、硬件 RNG
- [x] **v0.4.0**：ESP32-C3 原生 **USB-Serial/JTAG + UART0 双通道控制台**（XIAO 单线直连）与 **Moly Studio** 一体化工作台
- [x] **v0.5.1**：`512 KiB` 掉电安全片上文件系统 `MolyFS` + Rust-Lite `fn`/`try-catch`/`import`/位运算/`hex::byte`/原生 UTF-8 + ESP32-C3 `REGI2C` 硬件 ADC1 零点自校准 + 中/日/英三语可拖拽 **Moly Studio**
- [ ] **未来规划**：硬件 SPI 主机与外部中断、无线联网与 OTA、`.mapp` 原生动态程序加载、ESP32-C6 等更多 RISC-V 板卡支持

---

## Repository

- Releases & Workbench: [https://github.com/kaimi-xing/MolyOS](https://github.com/kaimi-xing/MolyOS)
- Author: **kaimi-xing**
