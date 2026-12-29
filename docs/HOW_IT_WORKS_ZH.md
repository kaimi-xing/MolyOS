# 3 分钟看懂 Moly OS 的 5 颗心脏

> **Moly OS** 是一套用纯 `no_std` Rust 从零写成的跨架构硬实时物联网操作系统。  
> 撇开厚重的教材术语，整套系统的核心设计浓缩在这 **5 颗心脏** 里——每一条直觉比喻都直接锚定真实内核源码（当前同步至 **`v1.5.1`**）：

---

## 🫀 心脏 #1：时间魔术师与“警察破门”法则

*对应源码：[`crates/moly-core/src/task/mod.rs`](../crates/moly-core/src/task/mod.rs) · [`crates/moly-core/src/sync.rs`](../crates/moly-core/src/sync.rs) · [`crates/moly-arch-riscv32/src/trap.rs`](../crates/moly-arch-riscv32/src/trap.rs) · [`crates/moly-arch-arm-cm/src/lib.rs`](../crates/moly-arch-arm-cm/src/lib.rs)*

### 1. 单核怎么“同时”干十件事？——抄草稿纸 + 造假现场
在单核单片机眼里，根本没有“真正的同时”。CPU 是个极其死板的执行器，同一微秒只能算一条指令。

Moly OS 实现硬实时并发的手法极其直接：
- 给每个任务发一张**档案卡（`TaskControlBlock`）**和一块**专属草稿纸（私有任务栈）**；
- 每隔 **1 毫秒**，硬件定时器敲响，调度器把任务 A 当前的全部寄存器抄进 A 的草稿纸，接着用**一条指令**把 CPU 的栈指针换到任务 B 的草稿纸，把 B 的记忆倒回 CPU——**每秒切换数百次，宏观上就像所有任务都在同时奔跑**；
- **最巧妙的是启动新任务**：新任务一次都没跑过怎么办？内核直接在它的草稿纸顶部**伪造一个“假装刚刚被中断暂停”的现场**（`init_task_stack`）！CPU 根本分不出真假，走完全相同的中断恢复路径就能丝滑启动它。
- **煤矿里的金丝雀（`0xA5`）**：内核在每块新栈底刷满魔数 `0xA5`。就像矿工提着金丝雀下井测瓦斯一样，从栈底往上数还剩多少字节完好的 `0xA5`，**零运行时开销**就能精确算出每个任务历史最深吃过多少字节栈空间（`ps` 命令里的栈水位线）。

### 2. 为什么单核也会死锁？——“警察破门”与反锁门闩
单核 MCU 上有个霸道的角色叫**硬件中断（ISR）**——比如串口突然冲进来一个字节。

把硬件中断想象成**警察破门而入**：不管任务 A 在屋里干什么，警察一脚踹开门喊“不许动！”，任务 A 立刻原地定格，**在警察离开之前绝对动弹不得**。

如果任务 A 和警察都要读写同一个串口接收缓冲区（`RX_RING`），且桌子上放了**唯一一把钥匙（自旋锁 `locked`）**：
- 若任务 A 正攥着钥匙，警察破门进来按住 A 不许动，同时死等：“谁拿着钥匙快交出来，不然我不走！”——**警察等 A 还钥匙，A 被警察按着动不了 → 永久死锁！**
- **Moly OS 的防死锁铁律（`IrqSpinLock`）**：
  > 进临界区之前：**先反锁防盗门（关中断）→ 再拿钥匙办事 → 办完先把钥匙放回桌上（解锁）→ 最后再拉开门闩（开中断）！**  
  > 警察敲门时先在硬件中断控制器里排队（Pending）等那几微秒；门闩一拉开，警察立刻冲进屋拿到空闲钥匙干活——极速且绝不死锁。  
  > *(真实战史：移植 ARM Cortex-M3 时，正是因为解锁和开中断差了 2 条指令，在 QEMU 里抓到了一只活生生的“警察骑脸死锁”，顺手给三个架构包全部焊上了 `compiler_fence(SeqCst)` 防编译器乱序屏障。)*

### 3. 为什么一套内核能同时跑在 RISC-V 32、ARM Cortex-M3 和 64 位 RISC-V 上？
因为 `moly-core` 压根不直接碰具体 CPU 的寄存器，它抽象出来的只是**“交换栈顶指针的路径本身”**：
- 无论底层是 RISC-V 全软件压栈，还是 ARM Cortex-M 硬件双栈（`MSP`/`PSP`）+ 最低优先级 `PendSV` 延迟切换，架构层对调度器只承诺一句话：**“给你一个旧栈顶整数 `current_sp`，算完优先级和时间片，还我一个新栈顶整数 `next_sp`”**。
- 脚下换什么指令集，`moly-core` 一行代码都不用改。

---

## 🫀 心脏 #2：“电台兵”的楚门世界 & 4 标签贴标机

*对应源码：[`crates/moly-osal/src/lib.rs`](../crates/moly-osal/src/lib.rs) · [`boards/esp32c3/src/radio/compat.rs`](../boards/esp32c3/src/radio/compat.rs) · [`crates/moly-net/src/lib.rs`](../crates/moly-net/src/lib.rs)*

### 1. 零 FreeRTOS 指挥闭源“电台兵”（`moly-osal`）
点灯和串口可以对着芯片手册直接写寄存器，但 **2.4 GHz Wi-Fi 和 BLE 5.0** 的射频校准、跳频、WPA2/WPA3 加密握手全封在芯片厂（乐鑫）的**闭源二进制 `.a` 库**里。

这个闭源库就像一个**只操作自家电台的“专业电台兵”**——他死绑着射频硬件，但**根本不知道外面是谁在指挥他**，只认出厂写死的 FreeRTOS 风格 C 语言军令（申请堆内存、建线程、信号量、队列、软件定时器）。
- 传统做法为了伺候电台兵，只能把庞大的 FreeRTOS + ESP-IDF 全家桶搬进来；
- Moly OS 用纯 Rust 搭了一座 **“楚门的世界”通用 C-RTOS 排插（芯片无关的 `moly-osal`）**，再配一个仅 **109 行的改名转接头（`compat.rs`）**——电台兵一喊口令，底层全由 Moly OS 自己的 1000 Hz 调度器和合并堆接管，零 FreeRTOS 直接起飞。

### 2. 4 标签贴标机（`LinkOps` → `moly-net`）
地球上几乎所有 Wi-Fi 和有线网卡拆完无线电波吐出来的包裹，全都遵守同一套国际标准——**IEEE 802.3 以太网帧（全世界统一的纸箱规格）**，只是每家厂商给收发函数起的名字五花八门。

Moly OS 直接在射频驱动和上层协议栈之间架了一台 **4 标签贴标机（`LinkOps`）**：
> 管你原厂函数叫什么名字，统一贴成 4 张标准标签：
> 1. `is_link_up()` — 链路通了吗？
> 2. `mac_addr()` — 硬件 MAC 地址是多少？
> 3. `pop_rx_frame()` — 递给我一个收到的标准以太网帧
> 4. `tx_frame(frame)` — 把打包好的以太网帧发出去

贴完标签送进芯片无关的纯 Rust 网络大脑 **[`crates/moly-net`](../crates/moly-net/src/lib.rs)**——**`smoltcp` TCP/IP、DHCPv4、DNS、UDP、HTTP/1.1、SNTP 对时、MQTT 3.1.1 和 200 ms 局域网无线 OTA** 全部一次写成、跨芯片复用。

---

## 🫀 心脏 #3：硬件“入职体检表”、冷酷安检门 & 乐高可裁剪内核

*对应源码：[`crates/moly-core/src/hal.rs`](../crates/moly-core/src/hal.rs) · [`crates/moly-core/Cargo.toml`](../crates/moly-core/Cargo.toml) · [`check-arch.sh`](../check-arch.sh) · [`boards/`](../boards/)*

### 1. “13 项必填 + 11 项选填”的入职体检表（`HAL v1`）
为什么 Moly OS 移植到一颗全新单片机只要 ~250–450 行 Rust？因为内核给全天下芯片印了一张冻结契约的**入职体检表（`BoardOps`）**：
- **13 项基础生命体征（必填）**：报家门、内存堆范围、CPU 切换 6 件套、微秒钟表、随机数、主串口收发、重启。填完这 13 项，**完整的 1000 Hz 抢占内核立刻开机运行**。
- **11 项顶配外设技能（选填打钩 `Option`）**：GPIO、UART1、SPI、PWM、I2C、ADC、Flash、看门狗、Wi-Fi/BLE 无线、硬件电源休眠（`PowerOps`）、A/B 双槽内核 OTA（`OtaOps`）。有硬件就填 `Some(...)`，没有就诚实填 `None`。
- **体面的优雅降级**：在无 Wi-Fi 的 ARM Cortex-M3 或 SiFive U540 上敲 `wifi scan`，内核冷静返回 `Wi-Fi unsupported on this board`，零死机、零 `#ifdef` 宏地狱。

### 2. 自动安检门 + 可拔插 Cargo `[features]`（裸核仅 `28.7 KiB`）
- **26 项自动扫描安检门（[`check-arch.sh`](../check-arch.sh)）**：CI 自动拦阻任何偷偷混入通用 crate 的芯片依赖、裸寄存器地址、非英文内核日志或本机隐私路径。
- **核心与交互彻底解耦（`v1.3.0`）**：`moly-core` 通过 `default = ["shell", "repl", "mapp"]` 拆成乐高积木，并由 CI 强制门禁校验无特征编译：
  - **开发全功能版**：`218.2 KiB`（ARM Cortex-M3 实测）
  - **无头 `.mapp` 生产版**（`--no-default-features --features mapp`）：**`88.5 KiB`**
  - **纯微内核版**（`--no-default-features`）：仅 **`28.7 KiB`**——功能再怎么往上长，3,500 行心脏内核永远轻盈。

---

## 🫀 心脏 #4：防断电储物柜、强迫症大扫除 & 体面收尸术

*对应源码：[`crates/moly-core/src/fs.rs`](../crates/moly-core/src/fs.rs) · [`crates/moly-core/src/mm/heap.rs`](../crates/moly-core/src/mm/heap.rs) · [`crates/moly-core/src/task/mod.rs`](../crates/moly-core/src/task/mod.rs)*

为了让单片机丢在实验室或现场 7×24 小时挂机不崩、不怕随时拔电源，内核内置了三项硬核机制：

### 1. 不怕拔电源的多块储物柜（`MolyFS v2` 写时复制）
SPI Flash 必须先整块 4 KiB 擦除才能写新数据——原地覆盖中途断电，旧文件就会灰飞烟灭。

`MolyFS v2` 把 1 MiB Flash 划成 **64 个 16 KiB 基本块**，支持 **`1..=4` 个连续块扩展**（单文件最大 **`64 KiB`**，小脚本只占 1 块、大二进制按需占多块），并用完整 64 位占位图防踩踏，严格执行三步流式提交（峰值额外内存仅 **4 KiB**）：
> **挑一段不重叠的连续空柜 → 逐扇区流式写完正文，最后一步才贴上带 CRC32 防伪指纹的 128 B 封条（版本号 `seq + 1`）→ 新柜封牢后，才擦除旧版本的全部连续块！**

任何微秒断电：封条未落盘则开机忽略半成品、**旧文件 100% 完好**；封条已落盘未擦旧柜则开机按 `seq` 降序挂载、**自动保留新版并回收旧块**。

### 2. 精确到 1 字节的“强迫症大扫除”（地址排序合并堆）
单片机没有 MMU，内存碎成小洞就开不出新任务。Moly OS 的全局堆把空闲块按物理地址严格排序，每次 `dealloc` 都向左右邻居检查：**只要相邻空地严丝合缝（`prev_addr + prev_size == cur_addr`），立刻融合成一整块大空地！** 反复并发创建销毁任务，`mem test` 稳稳 **0 字节泄漏、0 碎片漂移**。

### 3. “先礼后兵 + 竖小旗收尸”（零泄漏任务终止）
强杀任务藏着两大悖论：**直接枪毙**会导致任务持有的 Rust 堆对象没机会跑 `Drop`（永久内存泄漏）；**自己释放自己的栈**等于站在树枝上锯断脚下的树枝。

Moly OS 用四步优雅化解：
1. **协作取消**：`kill <id>` 置位 `cancelled = true`，唤醒任务并临时提权；
2. **体面析构**：任务沿正常调用链退出，所有堆对象自动 `Drop`（**0 字节泄漏**）；
3. **竖小旗退场**：标记 `Terminated`，竖起 `NEED_REAP = true` 立刻让出 CPU，绝不碰自己的栈；
4. **路人收尸**：下个活跃任务或 `idle` 看到小旗，安全把旧栈回收到全局堆。

---

## 🫀 心脏 #5：“通用游戏卡带”与微型虚拟卡带机（Wasm32 `.mapp` 沙箱）

*对应源码：[`crates/moly-core/src/mapp/`](../crates/moly-core/src/mapp/) · [`crates/moly-sdk/src/lib.rs`](../crates/moly-sdk/src/lib.rs) · [`tools/moly-cli/moly.py`](../tools/moly-cli/moly.py)*

串口 `.moly` 就像 Linux 里的 `.sh` 批处理小脚本，随手测引脚很爽，但遇到复杂协议、算法或第三方 `crates.io` 库时，你还是想在电脑里用真正的 **`rustc` 编译器**写标准 Rust。可 `rustc` 几百 MB 塞不进单片机；如果只在电脑上编译成某颗芯片的原生机器码再丢进去，又会像 **“任天堂的卡带插不进 PS5 和 Xbox”** 一样彻底绑死 CPU，而且单板机没有 MMU，App 写崩一次整块主板跟着陪葬。

Moly OS 给出的解法是第 5 颗心脏——**照着 WebAssembly (`Wasm32`) 国际规格书，用纯 `no_std` Rust 从零手搓一台极简袖珍“虚拟卡带机”**：

### 1. 面向“虚拟标准主机”刻通用卡带（一卡通插全平台）
`Wasm32` 本质上是一本全世界公认的《通用虚拟游戏卡带规格说明书》（定义了一套不依赖具体寄存器的“世界语指令单”）。
- 开发者在电脑上用标准 `#![no_std] #![forbid(unsafe_code)]` Rust 写应用（配合 [`moly-sdk`](../crates/moly-sdk/src/lib.rs) 与多文件命令行 [`moly-cli`](../tools/moly-cli/moly.py)），直接借用本机 `rustc` 强类型纠错与优化，1 秒刻出一张只有 4～9 KiB 的通用卡带 **`.mapp`**；
- 每台底层主机（**ESP32-C3、ARM Cortex-M3/M4/M33、64 位 SiFive U540** 及后续所有 `HAL v1` 目标板）肚子里都预装了同一款精简纯 Rust 虚拟卡带机，并直接插在心脏 #3 的 `HAL v1` 标准插口上——**同一张 `.mapp` 卡带免重烧内核直接推给任意芯片，插进去就能原样跑！**
- **插进不同主机还能自动认身份（`board::caps()`）**：同一张 `mesh_node.mapp` 卡带丢到异构多芯片集群里，发现主机带 Wi-Fi 就自动变身云端 `GATEWAY`，没 Wi-Fi 就自动变身 `WORKER`，通过 `MolyLink` / `uart1` 跨板协作。

### 2. 用“普通数组”当假内存：崩了安全退卡，绝不烧主板
单片机没有硬件 MMU，为什么卡带怎么折腾也踩不烂内核？
- 这台微型卡带机只从全局堆里划出一个**按 1 KiB 懒增长的普通字节数组 `Vec<u8>`**（跑起来实际常仅占 `~9 KiB`，硬顶 `48 KiB`）当卡带的“假内存宇宙”，且指令集天生禁止碰触真实硬件寄存器和中断开关；
- 卡带每读写 1 字节、每递纸条请内核点灯/发 MQTT，都要过一遍严格边界安检；哪怕卡带里故意写 `panic!()`、数组越界、除零或死循环（每 256 步瞄一眼 `cancelled` 旗），顶多弹出一条 `Trap` 提示并 **1 ms 安全退卡、整块数组 0 字节泄漏回收**——主板上的 1000 Hz 抢占调度器、Wi-Fi/TLS/BLE 和其他并发任务连根汗毛都不伤！
- *(而且物联网 MCU 平时 99% 的时间都在 `idle` 睡觉等 10～100 Hz 传感器，拿一点闲置的富余算力，换回“无 MMU 防崩隔离 + 200 ms 热换卡 + 跨芯片一卡通吃”，是一笔极划算的系统工程权衡。)*
