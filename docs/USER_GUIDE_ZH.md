# Moly OS v1.5.0 使用说明文档（用户手册）

> **跨架构裸机抢占式物联网操作系统 · `MolyLink` 3 架构集群互联 · A/B 双槽内核 OTA 回滚 · 纯 Rust BLE GATT 配网 · 纯 Rust TLS 1.3 · `MolyFS v2` + `logbuf` · Wasm32 `.mapp` & `moly-cli` · Moly Studio v1.5.0**
>
> **版本**：`v1.5.0` ｜ **作者**：`kaimi-xing` ｜ **文档语言**：中文 / [English](USER_GUIDE_EN.md) ｜ **开发与移植**：[开发者文档（中文）](DEVELOPER_GUIDE_ZH.md) / [Developer Guide (EN)](DEVELOPER_GUIDE_EN.md)

---

## 目录

1. [产品概述与核心定位](#1-产品概述与核心定位)
2. [支持的硬件与环境准备](#2-支持的硬件与环境准备)
3. [5 分钟快速上手](#3-5-分钟快速上手)
4. [Moly Studio v1.0.0 工作台全功能指南](#4-moly-studio-v100-工作台全功能指南)
5. [`moly>` Shell 完整命令手册](#5-moly-shell-完整命令手册)
6. [`repl>` 与 `.moly` 脚本语言指南](#6-repl-与-moly-脚本语言指南)
7. [典型物联网实战配方（可直接复制运行）](#7-典型物联网实战配方可直接复制运行)
8. [硬件安全保护、Flash 分区与常见问题排查](#8-硬件安全保护flash-分区与常见问题排查)

---

## 1. 产品概述与核心定位

**Moly OS** 是一套专为微控制器（MCU）与物联网边缘节点打造的轻量级抢占式实时操作系统，旨在同时兼顾**编译型硬实时多任务性能**与**交互式零重烧开发效率**：

- **硬实时抢占内核**：1000 Hz 硬件定时抢占调度、5 级优先级 + 5 ms 同级时间片轮转、无 GC 停顿、协作式零泄漏任务回收。
- **即敲即测的 `repl>` 硬件流模式**：打开串口直接操控 GPIO / PWM / I2C / SPI / ADC / UART1 / Wi-Fi / MQTT / BLE，支持多行粘贴、后台并发 `spawn` 与 `Ctrl+C` 瞬时打断。
- **一次烧录，永久免重烧（`MolyFS v2` + 局域网无线 OTA）**：只需首次烧录一次系统内核；日常写用户程序直接通过串口热上传到片上 `1,024 KiB` 防断电 `MolyFS v2`（单文件最高 `65,408 B`），或经由 Wi-Fi 通过 **📡 LAN OTA** 无线推送更新。
- **单芯片原生无线协议栈（ESP32-C3）**：零 FreeRTOS、零 ESP-IDF，由 Moly OS 调度器直接驱动 2.4 GHz Wi-Fi（WPA2/WPA3）、`smoltcp` TCP/IP（DHCPv4/DNS/UDP/HTTP/1.1）、SNTP 对时、MQTT 3.1.1 双向云控与 BLE 5.0 扫描。
- **跨架构 `HAL v1` 能力自适应**：同一内核已在 **ESP32-C3 (RV32IMC)**、**QEMU RISC-V 32 `virt`**、**ARM Cortex-M3 (`V2M-MPS2 AN385`)** 与 **64 位 SiFive Freedom U540 (`RV64IMAC`)** 四块芯片上验证通过；缺省外设自动优雅降级，绝不崩溃。

---

## 2. 支持的硬件与环境准备

### 2.1 支持的目标板卡

| 目标板卡 | CPU 架构 | 运行方式 | 已实现能力 |
| :--- | :--- | :--- | :--- |
| **Seeed Studio XIAO ESP32-C3**（旗舰推荐） | 32 位 RISC-V (`RV32IMC`, 160 MHz) | **真机 USB-C** / QEMU / Wokwi | 全部 11 项 HAL v1 能力（Wi-Fi、MQTT、BLE 5.0、SNTP、GPIO+EXTI、SPI2、I2C0、LEDC PWM、ADC1、UART1、TIMG0 看门狗、Flash KV、`MolyFS`） |
| **通用 ESP32-C3 开发板**（DevKitM-1 等） | 32 位 RISC-V (`RV32IMC`, 160 MHz) | **真机串口/USB** / QEMU | 与 XIAO ESP32-C3 一致（兼容 UART0 与原生 USB-JTAG 双通道） |
| **QEMU RISC-V 32 `virt`** | 32 位 RISC-V (`RV32IMC`) | 本地 WSL2 QEMU | 核心 13 钩子（1000 Hz 抢占调度、堆管理、IPC、REPL、JSON、JSONL `evt`） |
| **ARM V2M-MPS2 AN385** | 32 位 ARM Cortex-M3 (`Thumb-2`, 25 MHz) | 本地 WSL2 QEMU | 核心 13 钩子（SysTick + PendSV + CMSDK UART0 + 完整 REPL/调度） |
| **SiFive Freedom U540** | 64 位 RISC-V (`RV64IMAC`, 1 GHz) | 本地 WSL2 QEMU | 核心 13 钩子 + **真实 16 路 SiFive GPIO0 驱动** |

### 2.2 XIAO ESP32-C3 引脚映射速查

> **注意**：XIAO ESP32-C3 使用**外接 2.4 GHz 贴片天线**，在使用 Wi-Fi 或 BLE 功能前请务必将包装内的天线扣紧到板载 IPEX 接口上。

| 丝印引脚 | ESP32-C3 GPIO | 推荐用途 / 复用能力 |
| :--- | :--- | :--- |
| `D0` | `GPIO2` | 通用 GPIO / EXTI / **ADC1_CH2** / 红外或模拟传感器 |
| `D1` | `GPIO3` | 通用 GPIO / EXTI / **ADC1_CH3** / 旋钮电位器 |
| `D2` | `GPIO4` | 通用 GPIO / EXTI / **ADC1_CH4** / PWM / LED |
| `D3` | `GPIO5` | 通用 GPIO / EXTI / PWM（如 SG90 舵机） |
| `D4` | `GPIO6` | **I2C0 SDA**（推荐默认）/ 通用 GPIO / SPI |
| `D5` | `GPIO7` | **I2C0 SCL**（推荐默认）/ 通用 GPIO / SPI |
| `D6` | `GPIO21` | `UART0 TX` / 通用 GPIO |
| `D7` | `GPIO20` | `UART0 RX` / 通用 GPIO |
| `D8` | `GPIO8` | 通用 GPIO / LED / SPI SCK（启动引导脚，上电勿强拉低） |
| `D9` | `GPIO9` | 通用 GPIO / EXTI 按键（内部上拉，按下接地；Boot 键） |
| `D10` | `GPIO10` | 通用 GPIO / LED / SPI MOSI |

### 2.3 上位机环境要求（Windows / Linux / macOS）

- **Python 3.10+**（含 `pip`）：用于运行 **Moly Studio v1.0.0**。
- 一根支持**数据传输**的 USB-C 线（部分充电线无数据线，插电脑不会出现 COM 口）。
- （可选）若要在本地运行 4 架构 QEMU 仿真，需安装 WSL2 Ubuntu + 对应 QEMU 仿真器（详见开发文档）。

---

## 3. 5 分钟快速上手

### 第一步：安装依赖并启动 Moly Studio

```powershell
# 1. 安装依赖（仅首次执行）
pip install -r tools/moly-studio/requirements.txt

# 2. 启动工作台（Windows 也可直接双击根目录的 moly-studio.bat）
python tools/moly-studio/server.py
```

浏览器打开 **`http://127.0.0.1:8765`** 即可进入工作台（右上角可实时切换 **中 / 日 / EN** 界面语言）。

### 第二步：首次烧录 Moly OS v1.0.0 内核（仅需一次）

1. 将 XIAO ESP32-C3 通过 USB-C 接入电脑。
2. 在左侧 **「1. 设备连接 → 真机 COM」** 点 **↻** 刷新串口，选择带 **`★`** 标记的 **`ESP32-C3 Native USB-JTAG`**（如 `COM9`）。
3. 在 **「2. 内核固件烧录」** 选择 `moly-esp32c3-flash.bin`，勾选 **「烧录后自动连串口」**（日常升级内核**不要**勾选「全片擦除」，可完整保留 Flash KV 与 `MolyFS` 文件）。
4. 点击 **「⚡ 一键烧录到 ESP32-C3」**，约 15 秒后进度条变为绿色 **`✓ 已成功`**，终端自动连接并弹出 `moly>` 提示符，顶部状态栏出现 **`ESP32-C3 · HAL v1.0`** 徽章。

### 第三步：验证系统状态

点击终端上方快捷指令或直接输入：

```text
info
mem test
ps
```

看到 `Moly OS v1.0.0`、`HAL ABI : v1.0` 以及 `[mem] PASS: zero leak & complete coalescing!` 即代表你的板子已完全就绪！

---

## 4. Moly Studio v1.0.0 工作台全功能指南

### 4.1 布局与快捷键

- **收起/展开侧边栏**：点击左上角 **`◧`** 按钮或按 **`Ctrl+B`**，释放大屏空间专心写代码和看终端。
- **全区域自由拖拽缩放**：侧边栏、终端与底部工作区之间、文件栏与编辑器之间均带有拖拽分隔条（**双击分隔条**可一键恢复默认比例，拖拽偏好自动保存在浏览器本地）。
- **多行命令粘贴**：在终端输入框中直接粘贴多行 `moly>` 或 `repl>` 代码，Studio 会自动按行节拍顺序发送，不会丢字错乱。
- **即时中断**：前台脚本跑死循环时，点红色 **`Ctrl+C`** 按钮（或按 `Ctrl+C`）毫秒级打断。

### 4.2 多架构本地 QEMU 热切换（无需真机也能玩）

切换到左侧 **「1. 设备连接 → 本地 QEMU」**：
1. 在 **「目标架构 / 仿真板卡」** 下拉框任选 4 块板卡之一：
   - `ESP32-C3 (RV32IMC · Full IoT)`
   - `QEMU RISC-V 32 virt (RV32IMC · Core)`
   - `ARM V2M-MPS2 AN385 (Cortex-M3 · Thumb-2)`
   - `SiFive Freedom U540 (64-bit RV64IMAC · GPIO)`
2. 点击 **「一键启动并连接 QEMU」**。切换其他板卡时无需先点停止，直接改下拉框再点「一键启动并连接 QEMU」即可自动热切换。
3. 顶部状态栏会自动探测新板卡的 **`HAL v1` 能力集**，当前板卡不支持的外设快捷按钮会自动置灰提示。

### 4.3 `MolyFS` 文件管理与实时任务控制

- **「文件」Tab**：列出板载 `1,024 KiB` Flash 中的所有文件（`64 × 16 KiB` 连续多块槽位，单文件最大 `65,408 B`）。点击文件名载入右侧编辑器，可随时点击行内图标切换 **开机自启 (`自启`)**、**后台运行 (`▶`)**、**暂停 (`⏸`)**、**停止 (`■`)** 或 **删除 (`×`)**。
- **「任务」Tab**：实时显示所有内核任务（带 `SYS` 保护标签，防误杀）与用户任务（显示 CPU 毫秒耗时、栈高水位、运行/暂停状态），支持单任务暂停/恢复/销毁或一键 **「■ 全部停止」**。
- **右侧代码编辑器**：
  - 内置 9 个开箱即用的 `.moly` 模板（8 外设全家桶、LED、红外控舵机、DHT20 监测、防断线 CSV 记录、Wi-Fi 云上传、MQTT 双向云控等）。
  - **⬆ 上传**：CRC32 校验后 ~76 ms 写入板载 Flash。
  - **▶ 上传并运行**：写入 Flash 并立即作为独立后台并发任务拉起。
  - **📡 LAN OTA**：通过本机局域网 HTTP 无线推送到板载 Flash（板子与电脑连同一 Wi-Fi 时可拔线更新）。
  - **临时运行**：不写 Flash，自动切入 `repl>` 流式试跑。

### 4.4 可视化无线面板（Wi-Fi / KV 一键回连 / NTP / BLE 5.0 / MQTT）

切换到下方 **「无线」** Tab（仅具备无线能力的板卡可用，如真机 XIAO ESP32-C3）：

1. **Wi-Fi 配网与安全存 KV**：
   - 点击 **「扫描」** 发现周边 2.4 GHz AP（按信号强度 RSSI 降序 + 信号格显示），点击某行自动填入 SSID。
   - 在密码框输入密码（采用浏览器掩码输入框 + 静默 RPC 通道，**明文密码永远不会打印到终端日志**），勾选 **「存至 KV」**，点击 **「安全连接」**。
   - **下次重连无需再输密码**：直接点击旁边的 **「连已存 KV」** 按钮（或在终端输入 `wifi connect`），板子自动从 Flash KV 读取 `wifi_ssid` / `wifi_pass` 一键回连！
2. **NTP 一键对时**：Wi-Fi 连上后点击 **「NTP 对时」**，自动向 `pool.ntp.org` 校对真实 Unix 时间戳。
3. **BLE 5.0 雷达扫描**：点击 **「扫描蓝牙」**，Studio 会自动协同释放 2.4 GHz Wi-Fi 射频 → 切换 BLE 5.0 主动扫描 3 秒 → 展示周边蓝牙设备的信号格、MAC 地址与广播名（扫描后点「连已存 KV」可秒切回 Wi-Fi）。
4. **MQTT 3.1.1 控制台**：填入你的 Broker 主机、端口、可选账号密码后点击 **「连接」**，即可直接对任意 Topic 执行 **发布 (Pub)**、**订阅 (Sub)** 与 **拉取 (Recv)**。

### 4.5 实时 JSONL 遥测波形图

切换到下方 **「图表」** Tab：
- 只要板子在终端输出符合 `evt` 格式的 JSONL 数据（例如 `evt::kv("dht20", "temp_c", 22.5, "rh_pct", 45.2)`），Moly Studio 无需任何额外配置就会自动解析多路数值通道并实时绘制多色折线图。
- 支持 **暂停**、**清空** 与一键导出标准 **`.csv`** 数据文件，便于科研绘图与数据分析。

### 4.6 GitHub 一键检查更新

左侧 **「3. GitHub 版本更新」** 默认指向 `kaimi-xing/MolyOS`，点击 **「检查更新」** 可自动查询最新 Release 版本并一键下载官方预编译 `.bin` 固件到本地烧录列表。

---

## 5. `moly>` Shell 完整命令手册

> **小技巧**：单行内可用英文分号 `;` 串接多条指令，例如：`color on; info; ps`。

### 5.1 系统、调度与内存

| 命令 | 说明 | 示例 |
| :--- | :--- | :--- |
| `help` | 查看精简命令帮助 | `help` |
| `info` | 显示 OS 版本、HAL v1 ABI、板卡能力、CPU 频率、堆内存与调度统计 | `info` |
| `ps` | 查看全部任务 ID、名称、优先级、状态、CPU 耗时、切换次数与栈高水位 | `ps` |
| `run <app\|file.moly> [args]` | 并发拉起内置应用（`beacon`/`stress`/`pipe`）或板载 `.moly` 脚本 | `run beacon 150 3; run stress` |
| `pause <id\|name>` / `resume <id\|name>` | 暂停 / 恢复指定用户任务 | `pause 4` |
| `kill <id>` | 协作式安全销毁用户任务并回收栈内存（受保护内核任务不可杀） | `kill 4` |
| `mem` / `mem test` | 查看堆使用情况 / 运行多块分配、碎片化与完整合并零泄漏自检 | `mem test` |
| `time` / `time sync [ntp_host]` | 查看系统运行时间与当前 Unix 时间 / 通过 SNTP 对时（默认 `pool.ntp.org`） | `time sync` |
| `wdt status\|on <ms>\|feed\|off` | 硬件看门狗管理（`1000..60000 ms`，超时自动硬件复位） | `wdt on 10000` |
| `power status\|sleep <ms>\|deep <ms>` | 硬件电源管理：复位原因查询、80 MHz WFI 轻度休眠（不掉 USB）、RTC 深度休眠 | `power sleep 2000` |
| `color on\|off` | 开启或关闭 ANSI 彩色终端输出（默认关闭，保证纯文本串口兼容） | `color on` |
| `clear` / `echo <text>` / `calc <expr>` | 清屏 / 回显 / 定点高精度计算器 | `calc (0.1+0.2)*100-5` |
| `rand` / `reboot` | 输出真硬件 32 位随机数 / 触发硬件系统复位 | `reboot` |

### 5.2 `MolyFS` 片上文件系统与无线 OTA

| 命令 | 说明 | 示例 |
| :--- | :--- | :--- |
| `ls` / `fs ls [--raw]` | 列出 `MolyFS` 中的所有文件、大小、类型、自启标记与 CRC32 | `ls` |
| `cat <file>` | 查看文件内容 | `cat led_blink.moly` |
| `write <file> <text>` / `append <file> <text>` | 覆盖写入 / 追加写入数据或脚本文件（写时复制，断电安全） | `append log.csv 22.5,45.0` |
| `cp <src> <dst>` / `mv <old> <new>` / `rm <file>` | 复制 / 重命名 / 删除文件 | `rm old.moly` |
| `fs auto <file> on\|off` | 设置或取消该 `.moly` 文件的通电开机自启 | `fs auto net_boot.moly on` |
| `fs fetch <http://...> <file> [auto]` | 通过 HTTP 无线拉取远程/局域网 `.moly` 文件并 CRC32 落盘 Flash | `fs fetch http://192.168.1.5:8765/ota/app.moly app.moly` |
| `fs format` | 清空整个 `MolyFS` 分区（慎用） | `fs format` |

### 5.3 断电持久配置（Flash KV）

| 命令 | 说明 | 示例 |
| :--- | :--- | :--- |
| `kv list` | 列出所有保存在 Flash NVS 分区的键值对 | `kv list` |
| `kv set <key> <value>` | 写入持久化配置（自动 CRC32 落盘，断电不丢） | `kv set node_id lab-01` |
| `kv get <key>` / `kv del <key>` / `kv clear` | 读取 / 删除单个键 / 清空全部 KV | `kv get node_id` |

### 5.4 无线网络、MQTT、BLE 与结构化事件

| 命令 | 说明 | 示例 |
| :--- | :--- | :--- |
| `wifi on\|off\|status\|scan` | 开关 Wi-Fi 射频、查看状态与 IP/RSSI、扫描 2.4 GHz AP | `wifi scan` |
| `wifi save <ssid> [password]` | 一条命令将 Wi-Fi 凭据存入 Flash KV（`wifi_ssid` / `wifi_pass`） | `wifi save MyAP MyPass` |
| `wifi connect [<ssid> [password]]` | 连接 Wi-Fi；**省略参数时自动从 Flash KV 读取凭据直连！** | `wifi connect` |
| `wifi disconnect` | 断开当前 AP 连接 | `wifi disconnect` |
| `net udp <ip> <port> <msg>` | 发送 UDP 数据报 | `net udp 192.168.1.10 9000 hello` |
| `net http get <url>` | 发起 HTTP/1.1 GET 请求 | `net http get http://httpbin.org/ip` |
| `net http post <url> <body>` | 发起 HTTP/1.1 POST 请求 | `net http post http://httpbin.org/post {"ok":1}` |
| `mqtt connect <host> [port] [id] [user] [pass]` | 连接 MQTT 3.1.1 Broker（自动后台心跳保活） | `mqtt connect 192.168.1.10 1883 node1` |
| `mqtt pub <topic> <payload>` / `mqtt sub <topic>` | 发布消息 / 订阅主题 | `mqtt pub moly/temp 23.4` |
| `mqtt recv [timeout_ms]` / `mqtt status` / `mqtt close` | 阻塞拉取订阅消息 / 查看状态 / 断开连接 | `mqtt recv 5000` |
| `ble scan [duration_ms]` | 主动扫描 BLE 5.0 周边广播（需先 `wifi off`，Studio 会自动切换） | `ble scan 3000` |
| `ble adv start <name> [ms] [mfg_hex]` | 启动 BLE 5.0 广播信标（手机蓝牙/专业扫描器双可见，支持自定义厂商字节） | `ble adv start MolyBeacon 200` |
| `ble adv stop` / `ble status` | 停止 BLE 广播并释放 2.4 GHz 射频 / 查询蓝牙状态 | `ble adv stop` |
| `json <path> <json_str>` | 提取 JSON 嵌套字段或数组元素 | `json a.b[0] {"a":{"b":[42]}}` |
| `evt <topic> <val>` | 输出带微秒与 Unix 时间戳的 JSONL 事件（Studio 图表自动捕获） | `evt temp 23.5` |

### 5.5 工业硬件外设与 IPC

| 命令 | 说明 | 示例 |
| :--- | :--- | :--- |
| `gpio mode <pin> in\|out\|pu\|pd` | 配置引脚模式 | `gpio mode 4 out` |
| `gpio set <pin> 0\|1` / `get <pin>` / `toggle <pin>` | 写电平 / 读电平 / 翻转电平 | `gpio set 4 1` |
| `gpio irq <pin> rising\|falling\|any\|off` / `gpio status` | 开启硬件 EXTI 边沿中断 / 查看所有活跃引脚状态与中断计数 | `gpio irq 9 falling` |
| `pwm setup <ch> <pin> <freq>` / `duty <ch> <0..1000>` / `servo <ch> <0..180>` / `off <ch>` | 6 路 LEDC PWM 输出与 50 Hz 舵机角度直控 | `pwm setup 0 5 50; pwm servo 0 90` |
| `i2c on <sda> <scl> [freq]` / `scan` / `write` / `read` / `wr` / `off` | I2C0 主机总线扫描与收发 | `i2c on 6 7 100000; i2c scan` |
| `spi on <sck> <mosi> <miso> [cs] [freq] [mode]` / `xfer <hex>` / `loopback on\|off` / `off` | 硬件 SPI2 全双工主机传输与内部回环自测 | `spi on 8 10 9 - 1000000 0` |
| `adc read <pin>` / `adc mv <pin>` | 硬件零点自校准 12 位 ADC1 采样（`GPIO0..4`） | `adc mv 3` |
| `uart1 on <baud> [tx] [rx]` / `send` / `sendhex` / `recv` / `recvhex` / `loopback` / `off` | 第二串口（接 GPS/Modbus/雷达等外设模块） | `uart1 on 9600 21 20` |
| `ipc send <topic> <msg>` / `ipc status` | 向命名消息队列发送消息 / 查看 IPC 通道统计 | `ipc send alerts ok` |

---

## 6. `repl>` 与 `.moly` 脚本语言指南

在 `moly>` 下输入 `repl` 即可进入 **Rust-Lite 交互引擎**（输入 `exit` 返回 `moly>`，后台 `spawn` 任务继续运行）。写入 `MolyFS` 的 `.moly` 文件使用**完全相同的语法**。

### 6.1 核心语法速览

```rust
// 1. 变量、算术、位运算与原生 UTF-8 字符串
let a = 0x1A
let b = (a << 2) | 0x03
let label = "传感器读数: " + str(b)

// 2. 函数定义与返回值
fn clamp(v, lo, hi) {
    if v < lo { return lo }
    if v > hi { return hi }
    return v
}

// 3. 条件、循环与打断（for / while / loop / break / continue）
for i in 0..5 {
    print("step", i)
    time::sleep(100)
}

// 4. 异常隔离（硬件断线或网络超时不会让整段程序崩溃）
try {
    let raw = i2c::write_read(0x38, "AC 33 00", 6)
    let b1 = hex::byte(raw, 1)
    print("ok:", b1)
} catch e {
    print("[warn] sensor error:", e)
}

// 5. 模块导入（复用板载 MolyFS 中的驱动或工具库）
import("my_driver.moly")

// 6. 抢占式后台并发任务（独立栈，受 1000 Hz 调度器抢占）
let tid = spawn("blink", {
    gpio::mode(8, out)
    loop {
        gpio::toggle(8)
        time::sleep(500)
    }
})
```

### 6.2 内置函数与硬件命名空间总表

| 命名空间 | 可用接口 |
| :--- | :--- |
| **全局内置** | `print(...)`、`str(x)`、`len(s)`、`hex::byte(hex_str, idx)`、`import("file.moly")`、`spawn("name", { ... })` |
| **`gpio::`** | `mode(pin, in\|out\|pu\|pd)`、`set(pin, 0\|1)`、`get(pin)`、`toggle(pin)`、`irq_on(pin, "rising"\|"falling"\|"any")`、`irq_off(pin)`、`irq_count(pin)`、`wait_edge(pin, edge, timeout_ms)` |
| **`pwm::`** | `setup(ch, pin, freq_hz)`、`duty(ch, permille_0_1000)`、`servo(ch, deg_0_180)`、`off(ch)` |
| **`i2c::`** | `on(sda, scl[, freq_hz])`、`off()`、`scan()`、`write(addr, hex)`、`read(addr, n)`、`write_read(addr, hex, n)` |
| **`spi::`** | `on(sck, mosi, miso[, cs, freq_hz, mode])`、`off()`、`loopback(true\|false)`、`xfer(hex)` |
| **`adc::`** | `read_raw(pin)`、`read_mv(pin)` |
| **`uart1::`** | `on(baud[, tx, rx])`、`off()`、`loopback(bool)`、`send(str)`、`send_hex(hex)`、`recv([ms])`、`recv_hex([ms])` |
| **`wifi::`** | `on()`、`off()`、`scan()`、`connect()`（**无参自动读 KV！**）、`connect(ssid, pass[, timeout_ms])`、`ensure([retries])`（**断线自动重连守卫**）、`disconnect()`、`status()`、`ip()`、`rssi()` |
| **`net::`** | `udp_send(ip, port, msg)`、`http_get(url[, timeout_ms])`（**支持 `http://` 与纯 Rust TLS 1.3 `https://`**）、`http_post(url, body[, timeout_ms])`、`http_status()` |
| **`mqtt::`** | `connect([mqtts://]host[, port, client_id, user, pass])`（**支持明文 1883 与 TLS 1.3 加密 8883**）、`pub(topic, payload[, retain])`、`sub(topic)`、`recv([timeout_ms])`、`last_topic()`、`connected()`、`close()` |
| **`ble::`** | `scan([duration_ms])`、`scan_csv([ms])`、`adv_start(name[, interval_ms, mfg_hex])`、`adv_stop()`、`adv_status()` |
| **`power::`** | `status()`、`sleep(ms)`、`deep_sleep(ms)` |
| **`json::`** | `get(doc, path)`、`has(doc, path)` |
| **`evt::`** | `emit(topic, val)`、`kv(topic, k1, v1[, k2, v2, ...])` |
| **`fs::`** | `ls()`、`exists(name)`、`size(name)`、`read(name)`、`write(name, text)`、`append(name, text)`、`cp(src, dst)`、`mv(old, new)`、`rm(name)`、`auto(name, bool)`、`run(name)`、`fetch(http(s)://url, name[, auto])` |
| **`logbuf::`** | `push(line[, file, max_bytes])`、`count([file])`、`peek([n, file])`、`pop([n, file])`、`clear([file])`（**基于 MolyFS v2 的断网持久化环形队列**） |
| **`kv::`** | `set(key, val)`、`get(key)`、`del(key)` |
| **`ipc::`** | `send(topic, msg)`、`recv(topic[, timeout_ms])` |
| **`task::`** | `ps()`、`pause(id)`、`resume(id)`、`kill(id)`、`count()`、`yield()` |
| **`time::`** | `sleep(ms)`、`now_ms()`、`now_us()`、`sync([ntp_host])`、`epoch()`、`epoch_ms()` |
| **`sys::`** | `rand()`、`wdt_on(ms)`、`wdt_feed()`、`wdt_off()`、`reboot()` |

---

## 7. 典型物联网实战配方（可直接复制运行）

### 配方 1：通电自动连 Wi-Fi + NTP 对时（推荐设为 `autorun`）

先用 `wifi save <你的SSID> <你的密码>` 或 Moly Studio「存至 KV」保存凭据，再新建 `net_boot.moly` 勾选 **「开机自启」** 上传：

```rust
// 通电后后台自动从 Flash KV 读取 Wi-Fi 并同步真实时钟
try {
    let ip = wifi::connect()
    print("[boot] Wi-Fi ready:", ip)
    let ts = time::sync()
    print("[boot] NTP epoch:", ts)
} catch e {
    print("[boot] offline mode:", e)
}
```

### 配方 2：DHT20 温湿度采集 + Moly Studio 实时波形图

接线：DHT20 `SDA -> D4 (GPIO6)`、`SCL -> D5 (GPIO7)`、`VCC -> 3V3`、`GND -> GND`。运行后切到 Moly Studio **「图表」** Tab 即可看实时曲线：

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

### 配方 3：MQTT 双向云控 LED 与舵机 + 硬件看门狗护航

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

## 7.5 🦀 标准 Rust 沙箱应用（`.mapp` / `moly-sdk` / `moly-cli`，`v1.4.0` 增强）

Moly OS 内置零依赖纯 `no_std` Rust **Wasm32 沙箱引擎**（`crates/moly-core/src/mapp/`）：用标准 Rust (`rustc --target wasm32-unknown-unknown`) + `moly-sdk` 编写的 `.mapp` 字节码（支持最高 `64 KiB`），**无需重新编译内核**即可在 **ESP32-C3 / ARM Cortex-M3 / RISC-V 32 / RISC-V 64** 四种架构的板子上**同一份二进制直接运行**，且支持运行时 `board::caps()` 自省（同一份程序在带 Wi-Fi 的芯片上自动变身 `GATEWAY`，在无 Wi-Fi 芯片上自动变身 `WORKER`）、`uart1` 跨芯片串口互联、`ipc` 阻塞队列、纯 Rust TLS 1.3 **`https://` / `mqtts://`** 加密通信、`wireless::wifi_ensure()` 断线守护以及 **`logbuf`** 离线环形缓存断点续传。

### 方式 A：Moly Studio 浏览器一键开发
1. 在编辑器模板下拉框选择 **`🦀 hello.rs`**、**`🦀 dht20_rust.rs`**、**`🦀 mesh_node.rs`（跨芯片自组织节点）** 或 **`🦀 field_node.rs`（离线环形缓存 + HTTPS TLS 1.3 科研野外部署节点）**。
2. 点击工具栏 **`🦀 编译运行 .mapp`**：Studio 自动调用本地/WSL2 `cargo` 编出 `.mapp`，有 Flash 的板子写入 `MolyFS v2` 并运行，无 Flash 的板子（ARM Cortex-M3 / RV64）自动经 `mapp stream` 流式推入 RAM 执行。

### 方式 B：`moly-cli` 命令行多文件 Cargo 工程开发（`v1.3.0` 新增）
```bash
python tools/moly-cli/moly.py new my-node          # 一键生成标准多文件 Cargo 工程
python tools/moly-cli/moly.py build my-node        # 编译并校验大小/CRC32/槽位
python tools/moly-cli/moly.py push my-node --port COM9 --run
python tools/moly-cli/moly.py push my-node --ota --run   # 经本地 Moly Studio 无线 OTA 推送
```

### 常用 `mapp` Shell 命令
- `mapp info <file.mapp>`：查看 Wasm32 模块导入/导出/段信息
- `mapp exec <file.mapp>` / `mapp run <file.mapp>`：前台 / 后台运行（也可直接 `run <file.mapp>` 或 `fs auto <file.mapp> on` 开机自启）
- `mapp stream <name.mapp> [bg]`：纯 RAM 流式接收并执行（适配无 Flash 单片机）

---

## 8. 硬件安全保护、Flash 分区与常见问题排查

### 8.1 ESP32-C3 内置引脚安全守卫

为防止误操作导致板子死机或 USB 断连，Moly OS 在 HAL 层内置了硬件引脚保护：
- **`GPIO12 ~ GPIO17`（片内 SPI Flash 总线）**：所有 GPIO / PWM / I2C / SPI / UART1 命令都会直接拒绝操作这些引脚。
- **`GPIO18 ~ GPIO19`（原生 USB-JTAG/Serial D-/D+）**：拒绝设为普通 GPIO，防止误切断 USB 串口控制台。
- **`ADC1` 范围校验**：仅允许真硬件模拟通道 `GPIO0 ~ GPIO4`。

### 8.2 ESP32-C3 4 MiB Flash 分区布局

| 起始地址 | 大小 | 用途 |
| :--- | :--- | :--- |
| `0x0000_0000` | `36 KiB` | Bootloader + 分区表（`boards/esp32c3/partitions.csv`） |
| `0x0000_9000` | `24 KiB` | **Flash KV**（`nvs`，CRC32 校验，升级无损保留） |
| `0x0000_F000` | `8 KiB` | **`otadata`**（2 × 4 KiB 乒乓槽位状态表，兼容官方 Bootloader） |
| `0x0002_0000` | `1,472 KiB` | **`ota_0` 内核 A 槽**（`v1.5.0` 全功能固件约 `~948 KiB`） |
| `0x0019_0000` | `1,472 KiB` | **`ota_1` 内核 B 槽**（双槽 A/B 无线内核 OTA 目标与回滚槽） |
| `0x0030_0000` | `1,024 KiB` | **`MolyFS v2` 片上文件系统**（`64 × 16 KiB` 连续多块槽位，单文件最大 `65,408 B`） |

### 8.3 常见问题排查（FAQ）

1. **插上 ESP32-C3 看不到 COM 口？**
   - 确认使用的是支持**数据传输**的 USB-C 线；若板子卡在异常状态，按住板载 `BOOT (GPIO9)` 键再按一下 `RESET` 键即可强制进入 ROM 下载模式。
2. **Wi-Fi 扫不到热点或信号很弱？**
   - XIAO ESP32-C3 必须扣上外接 2.4 GHz 贴片天线；同时注意 ESP32-C3 仅支持 **2.4 GHz** 频段（不支持 5 GHz Wi-Fi）。
3. **ARM Cortex-M3 或 QEMU 模式下点「Wi-Fi 扫描」报错 `unsupported on this board`？**
   - 这是正常的 `HAL v1` 优雅降级提示：ARM `MPS2-AN385` 没有无线射频硬件，QEMU 也不模拟 2.4 GHz 无线电波；无线功能请在真机 ESP32-C3 上使用。
4. **烧录后开机自启脚本跑飞了怎么办？**
   - 在 Moly Studio 里按 **`Ctrl+C`** 或敲 `ps` → `kill <id>`，或用 `fs auto <file> off` 关闭自启；若完全阻塞，重新烧录时勾选一次「全片擦除」即可恢复出厂状态。
5. **BLE 扫描后 Wi-Fi 断开了？**
   - ESP32-C3 的 Wi-Fi 与 BLE 共享同一套 2.4 GHz 射频基带，两者互斥运行。扫描完 BLE 后点 Moly Studio **「连已存 KV」** 或敲 `wifi connect` 即可快速恢复 Wi-Fi。
