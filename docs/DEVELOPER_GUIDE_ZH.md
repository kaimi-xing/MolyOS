# Moly OS v1.5.0 开发与跨芯片移植文档（开发者手册）

> **可裁剪微内核架构 · `HAL v1` 冻结契约 · `MolyFS v2` · `moly-net` / `moly-osal` / `moly-sdk` 复用层 · Wasm32 `.mapp` 沙箱 · 跨架构移植实战**
>
> **版本**：`v1.5.0` ｜ **作者**：`kaimi-xing` ｜ **文档语言**：中文 / [English](DEVELOPER_GUIDE_EN.md) ｜ **使用手册**：[用户手册（中文）](USER_GUIDE_ZH.md) / [User Guide (EN)](USER_GUIDE_EN.md)

---

## 目录

1. [分层架构与 Crate 依赖铁律](#1-分层架构与-crate-依赖铁律)
2. [核心内核实现原理（`crates/moly-core`）](#2-核心内核实现原理cratesmoly-core)
3. [冻结的 `HAL v1` ABI 规范（`MOLY_HAL_ABI_V1`）](#3-冻结的-hal-v1-abi-规范moly_hal_abi_v1)
4. [CPU 架构层实现要点（`moly-arch-*`）](#4-cpu-架构层实现要点moly-arch-)
5. [芯片无关网络栈（`moly-net`）与通用 C-RTOS 兼容层（`moly-osal`）](#5-芯片无关网络栈moly-net与通用-c-rtos-兼容层moly-osal)
6. [手把手移植指南：为全新芯片/架构适配 Moly OS](#6-手把手移植指南为全新芯片架构适配-moly-os)
7. [Moly Studio v1.0.0 架构与 REST / WebSocket / RPC 协议](#7-moly-studio-v100-架构与-rest--websocket--rpc-协议)
8. [构建环境、5 道验证门禁与发布规范](#8-构建环境5-道验证门禁与发布规范)

---

## 1. 分层架构与 Crate 依赖铁律

Moly OS `v1.0.0` 采用严格的**五层解耦架构**，确保任何芯片型号、外设寄存器或总线差异都无法泄漏到核心内核与通用协议栈：

```mermaid
flowchart TD
    APP["应用与交互层<br/>Shell · Rust-Lite REPL · .moly · moly-app"]
    CORE["核心内核层 (100% 芯片无关)<br/>crates/moly-core: 1000 Hz 抢占调度 · 堆 · IPC · MolyFS · KV · JSON · evt"]
    STACK["芯片无关可复用栈<br/>crates/moly-net (smoltcp/HTTP/SNTP/MQTT)<br/>crates/moly-osal (C 堆/信号量/互斥锁/队列/软定时器)"]
    HAL["冻结的 HAL v1 ABI (MOLY_HAL_ABI_V1 = 0x0001_0000)<br/>13 必填核心钩子 + 9 可选外设子表"]
    ARCH["CPU 架构层 (按指令集家族复用)<br/>moly-arch-riscv32 | moly-arch-riscv64 | moly-arch-arm-cm"]
    BSP["板级支持包 BSP (每块板卡独立)<br/>boards/esp32c3 | boards/qemu-virt | boards/mps2-an385 | boards/sifive-u"]

    APP --> CORE
    CORE --> HAL
    STACK --> CORE
    BSP --> HAL
    BSP --> ARCH
    BSP --> STACK
```

### 依赖隔离铁律（由 `check-arch.sh` 静态强制门禁守护）

1. **`crates/moly-core`、`crates/moly-net`、`crates/moly-osal`、`crates/moly-app`** 严禁依赖任何芯片 PAC/HAL crate（如 `esp32c3`、`esp-wifi-sys`、`stm32*`），严禁出现裸硬件寄存器基址（MMIO 魔法数）。
2. **`boards/*` 是唯一允许触碰具体芯片 MMIO 寄存器的层级**，并且必须通过 `moly_core::hal::register_board(&BOARD)` 将硬件能力注册给内核。
3. **所有非 ESP32 板卡**（`qemu-virt`、`mps2-an385`、`sifive-u`）严禁引入任何 `esp*` 依赖。
4. **内核与 BSP 原生输出 100% 纯英文**（用户编写的 `.moly` 脚本内容及 Moly Studio 界面支持原生 UTF-8 中/日/英）。

---

## 2. 核心内核实现原理（`crates/moly-core`）

### 2.1 抢占式多任务调度器（`crates/moly-core/src/task/mod.rs`）

- **调度算法**：5 级静态优先级（`0 = idle`，`1..4` 业务与实时任务）+ 同优先级 `5 ms` 时间片轮转（1000 Hz 硬件定时节拍）。
- **任务状态机 (`TaskState`)**：
  - `Ready` / `Running`
  - `Sleeping(wake_us)`（单调微秒定时睡眠，0% CPU 占用）
  - `BlockedUart`（等待 UART0 RX 中断唤醒，0% CPU 占用）
  - `BlockedIpc(wake_us)`（等待命名 IPC、GPIO EXTI 边沿、Wi-Fi/OSAL 事件唤醒或超时）
  - `Paused`（用户可随时 `pause`/`resume` 挂起与恢复）
  - `Terminated`（进入延迟回收，由 `reap_terminated()` 在安全上下文释放任务栈，经 10 轮 spawn/kill 验证 **0 字节内存泄漏**）
- **栈安全与高水位监测**：每个任务栈按 16 字节对齐并在分配时填充哨兵字节（`STACK_CANARY = 0xA5`），`ps` 实时扫描栈底未被改写的字节数计算高水位（`used/max B`）。
- **受保护内核任务**：`idle`（ID 1）与 `shell`（ID 2）标记为 `protected = true`，拒绝 `pause`/`kill`。

### 2.2 临界区与多架构并发不变量（`crates/moly-core/src/sync.rs`）

`IrqSpinLock<T>` 是内核任务与硬件中断服务程序（ISR）共享数据的基石：
- 在无硬件原子指令的单核 MCU（如 `riscv32imc`，`target_has_atomic = "8"` 为假）上，关中断即可提供互斥；
- 在具备硬件原子指令的芯片（如 **ARM Cortex-M3 `LDREXB/STREXB`**、**64 位 RISC-V `RV64IMAC`**，`target_has_atomic = "8"` 为真）上，`IrqSpinLock::lock()` 会执行真实 CAS 自旋。

> **关键工程教训（所有内核开发者必须遵守的两条红线）**：
> 1. **严禁在 `IrqSpinLockGuard` 存活期间提前调用外层 `hal::irq_restore(saved)`**！必须先把锁 Guard 放在独立内部作用域释放（将 `locked` 写回 `false`），再恢复全局中断；否则在带硬件 CAS 的芯片上，一旦高频外设中断（如 ARM CMSDK 1 字节 UART0 突发包）恰好在“开中断 → 释放锁”的 2 条指令窗口打入，ISR 会永久自旋死锁。
> 2. **所有架构层的 `irq_save_disable()` / `irq_restore()` 严禁标记 `options(nomem)`**，且必须配合 `core::sync::atomic::compiler_fence(Ordering::SeqCst)`，防止 LLVM 优化器把临界区内的内存读写重排到开中断之后。

### 2.3 动态内核堆（`crates/moly-core/src/mm/heap.rs`）

- 双向链表空闲块合并分配器（First-Fit + 相邻空闲块前后即时 Coalescing），由 `IrqSpinLock` 保护实现 `#[global_allocator]`。
- 堆区域由各板卡的 `BoardOps::heap_region()` 动态上报（如 ESP32-C3 为 `249 KiB`，MPS2-AN385 与 SiFive U540 为 `256 KiB`），内核内置 `mem test` 可随时验证碎片合并与零泄漏。

### 2.4 掉电安全持久化存储（`kv.rs` 与 `fs.rs`）

1. **Flash KV（`crates/moly-core/src/kv.rs`）**
   - 魔数 `0x4D4F_4C59 ("MOLY")`，版本号 `1`，`4 KiB` 扇区 + `16 B` 头部（含 CRC32），单键最长 `64 B`、单值最长 `256 B`。
2. **`MolyFS v2`（`crates/moly-core/src/fs.rs`）**
   - 魔数 `0x4D46_5332 ("MFS2")`，版本号 `2`，以 **`16 KiB` 为基本分配块**（`4 × 4 KiB` Flash 扇区），支持 **`1..=4` 个连续块扩展**（单文件最大 **`65,408 B`**，ESP32-C3 分区 `0x300000..0x400000` 共 `64` 块 = `1,024 KiB`）。
   - **完整占位图 + 流式 4 KiB 写时复制（Copy-on-Write）**：写入前扫描全部 `64` 块占位图寻找不重叠的连续空闲区间，按 4 KiB 扇区流式写入载荷（即使写 64 KiB 文件，峰值额外堆内存也仅 `4 KiB`），最后提交 `128 B` CRC32 头部后再擦除旧版本的全部连续块；开机采用 3 趟按 `seq` 降序挂载，天然防断电、防副槽伪头部。
   - **Cargo `[features]` 模块化裁剪**：`moly-core` 提供 `default = ["shell", "repl", "mapp"]`（`repl` 自动依赖 `shell`，`mapp` 可完全独立无壳运行）；在 ARM Cortex-M3 上实测 `--no-default-features` 纯微内核 `.text` 仅 **`28.7 KiB`**，`--features mapp` 无头部署核仅 **`88.5 KiB`**。

### 2.5 Rust-Lite 硬件交互引擎（`crates/moly-core/src/repl/`）

- 轻量化三段式执行管线：`lexer.rs`（词法，带精确行号）→ `parser.rs`（混合语句 + 扁平 Pratt 优先级爬升表达式解析器，最大嵌套深度 32，防止栈溢出）→ `eval.rs`（求值器）。
- 协作取消机制：循环、睡眠与阻塞 I/O 均检查 `uart::foreground_cancel_flag()`（前台 `Ctrl+C`）与 `task::is_current_cancelled()`（后台 `kill`），确保任何用户死循环都能毫秒级安全退出并 100% 回收堆对象。

---

## 3. 冻结的 `HAL v1` ABI 规范（`MOLY_HAL_ABI_V1`）

定义位于 `crates/moly-core/src/hal.rs`。每个板卡启动时调用 `moly_core::hal::register_board(&BOARD)`，内核会强校验 `abi_version == MOLY_HAL_ABI_V1 (0x0001_0000)`。

### 3.1 `BoardCaps` 能力位图

| 位 | 常量名 | 对应子表 / 能力说明 |
| :---: | :--- | :--- |
| `0` | `BoardCaps::GPIO` | `GpioOps` 基本数字输入输出 |
| `1` | `BoardCaps::GPIO_EXTI` | `GpioOps::set_irq` 硬件边沿中断 |
| `2` | `BoardCaps::UART1` | `Uart1Ops` 辅助外设串口 |
| `3` | `BoardCaps::SPI` | `SpiOps` 硬件 SPI 主机 |
| `4` | `BoardCaps::PWM` | `PwmOps` 硬件 PWM / 舵机输出 |
| `5` | `BoardCaps::I2C` | `I2cOps` 硬件 I2C 主机 |
| `6` | `BoardCaps::ADC` | `AdcOps` 硬件模拟采样 |
| `7` | `BoardCaps::FLASH_KV` | `FlashOps::kv_region` 持久化 KV 分区 |
| `8` | `BoardCaps::FLASH_FS` | `FlashOps::fs_region` `MolyFS` 分区 |
| `9` | `BoardCaps::WDT` | `WdtOps` 硬件看门狗定时器 |
| `10` | `BoardCaps::WIFI` | `WirelessOps` Wi-Fi STA |
| `11` | `BoardCaps::NET` | `WirelessOps` UDP / HTTP / SNTP |
| `12` | `BoardCaps::MQTT` | `WirelessOps` MQTT 3.1.1 |
| `13` | `BoardCaps::BLE` | `WirelessOps` BLE 扫描 |

### 3.2 13 个必填核心钩子（最小点亮集合）

只要实现下面 13 个函数指针，一块全新芯片即可完整跑起 Moly OS 抢占内核、Shell、IPC、JSON、JSONL `evt` 与 Rust-Lite REPL：

| 分组 | 函数签名 | 说明 |
| :--- | :--- | :--- |
| 板卡与堆 | `info: fn() -> BoardInfo` | 上报板名、架构名、主频 MHz、SRAM KiB、tick Hz、GPIO 数 |
| | `heap_region: fn() -> (usize, usize)` | 上报 `(heap_start, heap_len)` 物理内存区间 |
| CPU 架构 | `irq_save_disable: fn() -> usize` | 屏蔽全局中断并返回原中断状态（**带内存屏障**） |
| | `irq_restore: fn(usize)` | 按先前状态恢复全局中断（**带内存屏障**） |
| | `wait_for_event: fn()` | 低功耗 `wfi` |
| | `trigger_yield: fn()` | 触发同步/异步上下文切换（RISC-V `ecall` / ARM `PendSV`） |
| | `init_task_stack: fn(usize, usize, usize) -> usize` | 在新栈顶伪造初始中断帧（`entry`, `arg`, `exit_trampoline`） |
| | `start_first_task: fn(usize) -> !` | 加载首个任务上下文并跳转（永不返回） |
| 时钟与随机 | `now_us: fn() -> u64` | 单调递增微秒时钟（须保证中断内外单调不回退） |
| | `hw_rand_u32: fn() -> u32` | 硬件 TRNG（无 TRNG 的板卡可用 `xorshift32` PRNG 替代） |
| 控制台 | `uart_write_byte: fn(u8)` | 主控制台轮询发送单字节 |
| | `uart_read_byte: fn() -> Option<u8>` | 非阻塞读主控制台 RX FIFO（RX ISR 内须调用 `moly_core::uart::on_rx_irq()`） |
| 复位 | `reboot: fn() -> !` | 硬件复位（如 `SYSRESETREQ` / RTC WDT / PMIC） |

### 3.3 9 个可选外设子表（优雅降级契约）

`BoardOps` 的后 9 个字段均为 `Option<&'static ...Ops>`：`gpio`、`uart1`、`spi`、`pwm`、`i2c`、`adc`、`flash`（需声明 `FlashGeometry { sector_size, write_align, erased_byte }`）、`wdt`、`wireless`。
任何设为 `None` 的子表，内核与 REPL 均会自动返回人类可读的 `"<subsystem> unsupported on this board"`，不触发 panic，Moly Studio 也会自动探测并置灰对应快捷功能。

---

## 4. CPU 架构层实现要点（`moly-arch-*`）

| 架构 Crate | 目标三元组 | 中断与上下文切换机制 | 关键设计细节 |
| :--- | :--- | :--- | :--- |
| **`moly-arch-riscv32`** | `riscv32imc-unknown-none-elf` | M-Mode 统一向量入口 + `ecall` 触发主动切换 | 32 位 `sw`/`lw` 保存 `TrapFrame`（32 寄存器 + `mepc`/`mstatus`）；使用 `mscratch` 隔离内核中断栈 |
| **`moly-arch-riscv64`** | `riscv64imac-unknown-none-elf` | M-Mode 64 位统一入口 + 64 位 `sd`/`ld` 帧 | 64 位 `TrapFrame`（272 字节，16 字节对齐）；多核 SoC 入口仅保留 Hart 0 启动，其余 Hart 停泊在 `wfi` |
| **`moly-arch-arm-cm`** | `thumbv7m-none-eabi` | ARMv7-M `MSP`/`PSP` 双栈分离 + `SysTick` (`0x80`) + `PendSV` (`0xFF`) | 任务运行在线程模式 `PSP`；异常与 ISR 运行在 `MSP`；`PendSV_Handler` 首指令即 `cpsid i`，硬件自动保存 `r0-r3/r12/lr/pc/xpsr`，软件仅 `stmdb/ldmia` 保存 `r4-r11`，通过 `bx 0xFFFFFFFD` 返回线程模式 |

---

## 5. 芯片无关网络栈（`moly-net`）与通用 C-RTOS 兼容层（`moly-osal`）

### 5.1 4 个回调即可接入完整 TCP/IP + MQTT 协议栈（`crates/moly-net`）

无论目标板卡使用内置 Wi-Fi（ESP32-C3/C6）、外置 Wi-Fi 协处理器（RP2040-W / CYW43439）还是 SPI 以太网（W5500），开发者都**不需要重写一行业务网络协议**——只需向 `moly_net` 提供 4 个以太网 L2 帧回调：

```rust
static MY_LINK: moly_net::LinkOps = moly_net::LinkOps {
    is_link_up: my_phy_link_up,     // fn() -> bool
    pop_rx_frame: my_rx_pop,        // fn() -> Option<Vec<u8>>
    tx_frame: my_tx_send,           // fn(&[u8]) -> Result<(), &'static str>
    mac_addr: my_mac_addr,          // fn() -> [u8; 6]
};
```

调用 `moly_net::ensure_started(&MY_LINK)` 后，即自动获得由独立后台网络任务驱动的 `smoltcp` TCP/IP、DHCPv4、DNS、UDP、HTTP/1.1 `GET`/`POST`、SNTP 对时与纯 Rust **MQTT 3.1.1 客户端**（含 `PINGREQ` 自动保活与 QoS 1 `PUBACK`）。

### 5.2 用 `crates/moly-osal` 极简对接闭源厂商 C 无线库

多数无线芯片厂商（乐鑫 `esp-wifi-sys`、博流 BL616、瑞昱 RTL8720、Nordic SoftDevice）仅提供依赖 FreeRTOS/POSIX 原语的闭源 C 二进制库。`moly-osal` 直接在 `moly-core` 调度器与堆之上提供了芯片无关的通用 OSAL 原语：
- C 堆适配：`malloc` / `free` / `calloc` / `realloc` / `zalloc`（带 8 字节魔数防双重释放头）
- C 字符串与时间垫片：`strdup` / `strnlen` / `strrchr` / `atoi` / `strcasecmp` / `gettimeofday` / `sleep` / `usleep`
- 0%-CPU 阻塞并发原语：计数信号量（含 `*_from_isr`）、递归/非递归互斥锁、字节环形队列（含 `*_from_isr`）、事件组、线程私有信号量、独立软件定时器轮（`sw_timer_*`）与 C-ABI 任务创建/销毁。
- 通过 `moly_osal::register_isr_yield_hook(board_isr_yield)` 绑定板级中断唤醒钩子，ESP32-C3 的整个无线兼容胶水层 `boards/esp32c3/src/radio/compat.rs` 仅需 **109 行代码**！

---

## 6. 手把手移植指南：为全新芯片/架构适配 Moly OS

以下流程已在 **ARM Cortex-M3** 与 **64 位 SiFive Freedom U540（首次盲测 25/25 一次过）** 上得到实战验证：

### 第 1 步：确定 CPU 架构层
- 若新芯片属于 RV32 / RV64 / ARM Cortex-M3/M4：直接复用现有的 `moly-arch-riscv32`、`moly-arch-riscv64` 或 `moly-arch-arm-cm`（0 行汇编！）。
- 若属于全新指令集（如 Cortex-M0+ / Xtensa / ARM64）：新建 `crates/moly-arch-<isa>/`，实现 6 个 CPU 钩子，务必遵守第 2.2 节的内存屏障与关中断顺序红线。

### 第 2 步：创建板级 Crate `boards/<board-name>/`
参考最接近的已有板卡复制骨架：
- 32 位 RISC-V 极简参考：`boards/qemu-virt/src/main.rs`（~318 行）
- ARM Cortex-M3 参考：`boards/mps2-an385/src/main.rs`（~293 行）
- 64 位多核 + 真实 GPIO 参考：`boards/sifive-u/src/main.rs`（~450 行）
- 全功能 IoT 旗舰参考：`boards/esp32c3/src/main.rs`

编写链接脚本 `linker.ld` 时重点核对：
1. Flash 执行（XIP）芯片必须在 `Reset_Handler` 中完成 `.data` 从 LMA（Flash）到 VMA（SRAM）的拷贝以及 `.bss` 清零；
2. 明确导出 `_boot_stack_top`、`_heap_start`、`_heap_end`（8/16 字节对齐）。

### 第 3 步：注册 `BoardOps` 并启动内核
```rust
static MY_BOARD: BoardOps = BoardOps {
    abi_version: MOLY_HAL_ABI_V1,
    caps: BoardCaps(BoardCaps::GPIO), // 按真实已实现子表声明
    info: board_info,
    heap_region,
    irq_save_disable: moly_arch_arm_cm::irq_save_disable,
    irq_restore: moly_arch_arm_cm::irq_restore,
    wait_for_event: moly_arch_arm_cm::wait_for_event,
    trigger_yield: moly_arch_arm_cm::trigger_yield,
    init_task_stack: moly_arch_arm_cm::init_task_stack,
    start_first_task,
    now_us: moly_arch_arm_cm::systick_now_us,
    hw_rand_u32: prng_u32,
    uart_write_byte,
    uart_read_byte,
    reboot: moly_arch_arm_cm::aircr_system_reset,
    gpio: Some(&MY_GPIO_OPS),
    uart1: None, spi: None, pwm: None, i2c: None,
    adc: None, flash: None, wdt: None, wireless: None,
};

fn board_boot() -> ! {
    let _ = moly_arch_arm_cm::irq_save_disable();
    uart_init();
    timer_init_1khz();
    hal::register_board(&MY_BOARD);
    moly_core::start(moly_app::init)
}
```

### 第 4 步：接入测试与工具链
1. 将新 crate 加入根目录 `Cargo.toml` 的 `workspace.members`（如使用独立目标三元组，可参考 `boards/mps2-an385` 使用 `exclude` 或独立 `--target` 构建）。
2. 在 `run.sh` 新增 `--board <name>` 分支，在 `tools/moly-studio/server.py` 与 `index.html` 的板卡下拉列表中注册。
3. 编写自动化测试脚本 `test-<board>.sh`，**务必同时覆盖多字节突发输入（TCP/高速串口）与 1000 Hz 抢占调度测试**，并确保 `bash check-arch.sh` 100% 通过。

---

## 7. Moly Studio v1.0.0 架构与 REST / WebSocket / RPC 协议

### 7.1 架构概览

- **后端**（[tools/moly-studio/server.py](../tools/moly-studio/server.py)）：单文件 Python FastAPI + `uvicorn` + `pyserial` + `esptool`，默认监听 `0.0.0.0:8765`（本机浏览器访问 `127.0.0.1:8765`，局域网板卡经 `<LAN-IP>:8765/ota/<file>` 拉取无线 OTA）。
- **前端**（`tools/moly-studio/static/`）：零构建工具链、零外部 CDN 依赖的原生 HTML/CSS/JS（`app.js` 负责终端/烧录/MolyFS/任务/三语国际化；`iot_v1.js` 负责 HAL 能力自探测、无线面板、LAN OTA 与 Canvas 波形图）。

### 7.2 静默串口 RPC 协议与隐私保护

- `TerminalBridge` 通过 `_rpc_lock` 串行化后台控制指令，并打开 `_rpc_suppress_ui = True` 抑制中间协议帧回显到用户终端。
- **密码掩码安全通道**：Wi-Fi 与 MQTT 密码经由 POST JSON → 静默串口 RPC 直接发往板卡，**绝不写入终端 DOM、导出日志或任何本地配置文件**。
- **`MolyFS` 串口传输协议**：
  - 列目录：`fs ls --raw` → `MFS_LS_BEGIN` / `S <used> <max> <used_b> <total_b>` / `F <name> <size> <flags> <crc32>` / `MFS_LS_END`。
  - 上传：`fs upload <name> [auto]` → 分行 Base64 载荷 → `EOF <CRC32_HEX>` → 板端校验 CRC32 后返回 `MFS_UPLOAD_OK`。

### 7.3 REST API 与 WebSocket 端点全表

| 方法 / 协议 | 路径 | 说明 |
| :--- | :--- | :--- |
| `GET` | `/api/info` | 返回 Studio 版本、本地 OS 版本、本机 LAN IP、QEMU 与终端连接状态 |
| `GET` | `/api/board/info` | 探测当前连接板卡的 OS 版本、`HAL ABI` 与 `BoardCaps` 列表 |
| `GET` | `/api/ports` / `/api/firmware` | 枚举 Windows/Linux COM 串口与本地/已下载 `.bin` 固件 |
| `GET` / `POST` | `/api/qemu/status` · `/start` · `/stop` | 查询、启动（支持不同板卡自动热切换）或停止本地 WSL2 QEMU |
| `GET` / `POST` | `/api/fs/list` · `/upload` · `/download` · `/delete` · `/autorun` · `/run` · `/stop` | 完整 `MolyFS` 文件管理与任务拉起/停止 |
| `GET` / `POST` | `/api/tasks` · `/api/tasks/action` · `/api/tasks/stop_all` | 实时任务列表、单任务暂停/恢复/销毁、全部停止用户任务 |
| `GET` / `POST` | `/api/wireless/status` · `/wifi/scan` · `/wifi/connect` · `/wifi/off` · `/ntp` · `/ble/scan` | 无线状态、扫描、安全连接（支持 `from_kv: true` 免参直连 KV）、NTP 与自动射频切换 BLE 扫描 |
| `POST` | `/api/wireless/mqtt/connect` · `/pub` · `/sub` · `/recv` · `/close` | MQTT 3.1.1 客户端全生命周期控制 |
| `POST` / `GET` | `/api/ota/push` · `/ota/{filename}` | 暂存 `.moly` 到局域网 HTTP 端点并驱动板卡执行 `fs fetch` 无线落盘 |
| `POST` | `/api/github/check` · `/api/github/download` | 检查 GitHub Releases 最新版本并下载官方 `.bin` 资产 |
| `WebSocket` | `/ws/terminal` · `/ws/flash` · `/ws/build` | 双向实时串口/TCP 终端流、烧录进度流、WSL2 本地编译日志流 |

### 7.4 实时 JSONL 遥测事件规范（`evt`）

只要设备串口输出单行合法 JSON 且包含 `ts_us` / `ts_ms` / `topic` 之一，Moly Studio `iot_v1.js` 即自动提取其中所有数值型字段（或纯数字字符串）实时绘制折线图：

```json
{"ts_us":48291000,"epoch_s":1798359947,"topic":"dht20","temp_c":"21.6","rh_pct":"42.8"}
```

---

## 8. 构建环境、5 道验证门禁与发布规范

### 8.1 构建工具链要求（WSL2 Ubuntu 22.04）

- Rust 目标三元组：
  ```bash
  rustup target add riscv32imc-unknown-none-elf riscv64imac-unknown-none-elf thumbv7m-none-eabi
  ```
- 镜像与仿真工具：`espflash`、Espressif `qemu-system-riscv32`、标准 `qemu-system-riscv32` / `qemu-system-riscv64` / `qemu-system-arm`。
- **WSL2 关键性能与稳定性提示**：务必设置 `export CARGO_TARGET_DIR="$HOME/.cache/moly-os-target"`（位于 WSL2 原生 ext4 文件系统），避免在 `/mnt/` 9P NTFS 挂载目录下运行 Cargo 触发 `build_script_build` 偶发段错误与编译缓慢问题（项目内所有 `run.sh` 与 `test*.sh` 均已自动内置此配置）。

### 8.2 5 道强制验证门禁（发版前必须 100% 通过）

```bash
bash check-arch.sh       # 门禁 1：20 项静态架构隔离、HAL v1 ABI、纯英文内核与零密钥泄露检查
bash test.sh             # 门禁 2：ESP32-C3 (RV32IMC) 编译打包 + 47 项完整回归（含零泄漏、KV、MolyFS、SPI/EXTI/WDT）
bash test-virt.sh        # 门禁 3：QEMU RISC-V 32 virt — 23 项跨芯片核心回归
bash test-arm-cm3.sh     # 门禁 4：ARM Cortex-M3 (Thumb-2) — 23 项跨指令集回归
bash test-sifive-u.sh    # 门禁 5：64 位 SiFive FU540 (RV64IMAC) — 25 项跨位宽 + 真实 GPIO 回归
```

### 8.3 开源协议与 GitHub Actions 自动发布

- 本项目以 **`MIT OR Apache-2.0`** 双协议完全开源（见根目录 `LICENSE-MIT` 与 `LICENSE-APACHE`）。
- 每次提交或 PR 都会自动触发 `.github/workflows/release.yml`：运行 `check-arch.sh`（20 项架构与隐私门禁）、三大架构 QEMU 实时回归测试（`test-virt.sh`、`test-arm-cm3.sh`、`test-sifive-u.sh`）、`moly-board-esp32c3` 编译打包以及 Moly Studio 语法校验。
- 推送 `v*` 标签（如 `git tag v1.0.0 && git push origin v1.0.0`）会自动创建 GitHub Release 并附带预编译 `moly-esp32c3-flash.bin`、`moly-esp32c3.elf` 与 `SHA256SUMS.txt`，供 Moly Studio 一键拉取更新。
