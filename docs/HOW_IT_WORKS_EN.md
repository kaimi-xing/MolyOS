# 🎃 How Moly OS Works: The 4 Hearts Explained in 3 Minutes

> **What is Moly OS?** A bare-metal, cross-architecture preemptive IoT operating system written in pure `no_std` Rust.  
> Instead of burying you in 50 pages of textbook jargon, here is the entire ~600-line "soul" of **Moly OS v1.0.0** explained through **4 intuitive mental models** — each anchored directly to the real kernel source code.

---

## 🫀 Heart #1: The Time Magician & The "Police Raid" Rule

*Source: [`crates/moly-core/src/task/mod.rs`](../crates/moly-core/src/task/mod.rs) · [`crates/moly-core/src/sync.rs`](../crates/moly-core/src/sync.rs) · [`crates/moly-arch-riscv32/src/trap.rs`](../crates/moly-arch-riscv32/src/trap.rs) · [`crates/moly-arch-arm-cm/src/lib.rs`](../crates/moly-arch-arm-cm/src/lib.rs)*

### 1. How Does One CPU Core Run Ten Tasks "At Once"? — Scratchpads & Forged Crime Scenes
A single-core microcontroller has zero true parallelism. The CPU is a stubborn worker holding only one set of registers at a time.

Moly OS creates hard real-time concurrency with three clean tricks:
- **Private Scratchpads (`TaskControlBlock` + Stack)**: Every task gets an ID card and its own heap-allocated stack.
- **1000 Hz Context Switching**: Every **1 millisecond**, a hardware timer interrupts the CPU. Moly freezes Task A by copying all of its registers onto Task A's stack, swaps the stack pointer `SP` to Task B's stack in **one instruction**, and pours Task B's registers back into the CPU.
- **Forging a Crime Scene (`init_task_stack`)**: How do you start a brand-new task that has never run before? You **fake a trap frame** at the top of its fresh stack so it looks *identical* to a task that was just paused by an interrupt! The CPU can't tell the difference and jumps straight into the new task via the exact same restore path.
- **Canary in the Coal Mine (`0xA5`)**: Every fresh stack is painted bottom-to-top with the magic byte `0xA5`. Just like miners carrying a canary underground to detect gas, checking how many untouched `0xA5` bytes remain at the bottom gives exact historical peak stack usage (`ps`) with **zero runtime overhead**.

### 2. How Can a Single Core Deadlock? — "Police Raid" & Latching the Door
A hardware interrupt (ISR) — like a byte arriving over UART — is not a polite neighbor. Think of it as **the police kicking down your door**:
- No matter what Task A is doing inside the room, the instant the police burst in and yell *"Freeze!"*, Task A is paralyzed until the police leave.
- Now suppose Task A and the police share one UART ring buffer (`RX_RING`) guarded by a single key (`locked` spinlock). If Task A is holding the key when the police kick the door down and refuse to leave until whoever holds the key hands it over... **the police wait for Task A, and Task A can never move while the police are in the room → instant permanent deadlock.**
- **Moly's Iron Rule (`IrqSpinLock`)**:
  > Before entering the critical section: **bolt the door first (disable IRQs) → grab the key → finish in microseconds → put the key back FIRST (unlock) → unbolt the door LAST (restore IRQs)!**  
  > If the police knock while the door is bolted, the hardware interrupt controller keeps them queued (*Pending*). The nanosecond you unbolt the door, the police jump straight to the front of the line, grab the free key, and finish cleanly.  
  > *(Real war story: porting to ARM Cortex-M3 caught a live 2-instruction bug where we unbolted the door 2 instructions before putting the key back — which also led us to lock down `compiler_fence(SeqCst)` across all 3 CPU architectures so LLVM can never reorder memory writes across an IRQ barrier!)*

### 3. Why Does One Kernel Run Unmodified on RISC-V 32, ARM Cortex-M3, and 64-bit RISC-V?
Because `moly-core` never touches CPU-specific registers. Whether the chip uses RISC-V's software-stacked `TrapFrame` or ARM Cortex-M's dual `MSP`/`PSP` stacks + lowest-priority `PendSV` deferred switching, the architecture layer presents one tiny contract to the scheduler: **"Hand me an old stack pointer `usize`; hand back the next task's stack pointer `usize`."**

---

## 🫀 Heart #2: The Truman Show for Radio Operators & The 4-Label Machine

*Source: [`crates/moly-osal/src/lib.rs`](../crates/moly-osal/src/lib.rs) · [`boards/esp32c3/src/radio/compat.rs`](../boards/esp32c3/src/radio/compat.rs) · [`crates/moly-net/src/lib.rs`](../crates/moly-net/src/lib.rs)*

### 1. Native Wi-Fi & BLE 5.0 with Zero FreeRTOS (`moly-osal`)
You can blink LEDs from a datasheet, but **2.4 GHz Wi-Fi and BLE 5.0** RF calibration and WPA2/WPA3 crypto live inside Espressif's closed-source `.a` binary blobs.

Think of those blobs as a **specialized Radio Operator**:
- The operator is welded to ESP32-C3 radio silicon, **but has no idea who is running the OS outside**. It only speaks a handful of standard FreeRTOS-style C commands (`malloc`, counting semaphores, recursive mutexes, byte queues, software timers, C task spawn).
- Instead of dragging in all of FreeRTOS + ESP-IDF, Moly OS builds a tiny **"Truman Show" C-RTOS adapter (`moly-osal`)** plus a **109-line symbol shim (`compat.rs`)** backed directly by Moly's own 1000 Hz scheduler and heap. The Radio Operator happily runs at full native speed — completely unaware FreeRTOS isn't even there!

### 2. The 4-Label Tagging Machine (`LinkOps` → `moly-net`)
Good news: almost every Wi-Fi and wired Ethernet chip on Earth hands you the **exact same standardized shipping container** at Layer 2 — an **IEEE 802.3 Ethernet frame**.  
Bad news: every chip vendor gives its send/receive functions wildly different names.

So Moly puts a **4-label tagging machine (`LinkOps`)** right between the radio driver and the upper protocol stack:
> Trusting the standard Ethernet box inside, **relabel whatever vendor function you have into 4 Moly labels**:
> 1. `is_link_up()` — Is the link alive?
> 2. `mac_addr()` — What is your hardware MAC?
> 3. `pop_rx_frame()` — Hand me one incoming Ethernet box!
> 4. `tx_frame(frame)` — Ship this outgoing Ethernet box!

Everything above those 4 labels lives in chip-agnostic pure Rust ([`crates/moly-net`](../crates/moly-net/src/lib.rs)): **`smoltcp` TCP/IP, DHCPv4, DNS, UDP, HTTP/1.1, SNTP time sync, MQTT 3.1.1 (IoT pub/sub group chat), and 200 ms cable-free LAN OTA**. Write it once, reuse it unchanged on every networked board forever.

---

## 🫀 Heart #3: The Hardware "Onboarding Form" & Customs Gate

*Source: [`crates/moly-core/src/hal.rs`](../crates/moly-core/src/hal.rs) · [`check-arch.sh`](../check-arch.sh) · [`boards/`](../boards/)*

### 1. The "13 Mandatory + 9 Optional" Onboarding Checklist (`HAL v1`)
Porting Moly OS to a new microcontroller works like handing a new hire a standardized **onboarding checklist (`BoardOps`)**:
- **13 Mandatory Vital Signs**: Board info, heap range, 6 CPU arch hooks, microsecond clock, RNG, UART0 RX/TX, and reboot. Fill in just these 13 entries (~250–320 lines of Rust) and **the full 1000 Hz preemptive kernel, Shell, and live REPL boot immediately**.
- **9 Optional Peripheral Checkboxes (`Option<&'static ...Ops>`)**: GPIO, UART1, SPI, PWM, I2C, ADC, Flash, Watchdog, and Wireless. Have the silicon? Check the box (`Some(...)`). Don't have it? Honestly put `None`.
- **Graceful Degradation (Zero `#ifdef` Hell)**: Run `wifi scan` on a board without Wi-Fi (like ARM Cortex-M3 or SiFive U540) and Moly calmly replies `Wi-Fi unsupported on this board` — no crash, no compile-time macro soup.

### 2. Automated Customs Inspection (`check-arch.sh`)
Architectural discipline rots if it relies on memory alone. Every commit passes through a **20-check automated customs gate ([`check-arch.sh`](../check-arch.sh))** in CI: if anyone accidentally leaks an `esp32` dependency, raw chip register address, non-English kernel log, or secret into the shared crates, the build fails in 3 seconds.

---

## 🫀 Heart #4: Power-Loss Cabinets, OCD Heap Sweeping & Polite Eviction

*Source: [`crates/moly-core/src/fs.rs`](../crates/moly-core/src/fs.rs) · [`crates/moly-core/src/mm/heap.rs`](../crates/moly-core/src/mm/heap.rs) · [`crates/moly-core/src/task/mod.rs`](../crates/moly-core/src/task/mod.rs)*

To survive months unattended in a real lab or warehouse — even if someone kicks out the power cord mid-write — Moly relies on three survival mechanisms:

### 1. Copy-on-Write Cabinets (`MolyFS`)
SPI Flash cannot overwrite bytes in place; you must erase an entire 4 KiB sector before rewriting. Overwriting in place risks wiping your file if power drops halfway.

`MolyFS` splits Flash into 32 independent 16 KiB lockers and strictly obeys a 3-step commit:
> **Bake the new version (`seq + 1`) in an empty locker → write the payload first, stamp the 128-byte CRC32 header seal LAST → only erase the old locker AFTER the new seal is committed.**

Pull the plug at *any* microsecond:
- Before the seal lands → the half-baked locker is ignored on boot, **old file 100% intact**.
- After the seal lands but before erasing the old locker → boot compares `seq`, **automatically keeps the newer commit and sweeps the stale locker**.

### 2. Byte-Exact OCD Heap Sweeping (Coalescing Free-List)
MCUs have no virtual memory (MMU). Without coalescing, repeated allocations shatter RAM into unusable tiny holes.  
Moly's global allocator keeps all free blocks strictly sorted by physical address. On every `dealloc`, it checks both neighbors down to the exact byte (`prev_addr + prev_size == cur_addr`) and **immediately merges adjacent free chunks back into one contiguous block**. Result: **0-byte leaks and zero fragmentation drift** across repeated spawn/kill stress tests (`mem test`).

### 3. Polite Eviction & The Graveyard Flag (Zero-Leak Task Teardown)
Killing a running task faces two classic OS paradoxes:
- **Hard-killing leaks garbage**: If you immediately delete a script task's record, Rust's `Drop` destructors never run — every heap string or AST it held becomes an orphaned ghost leak.
- **A task cannot bury itself**: The `dealloc` function freeing the task's stack is *currently running on that very stack* — you can't saw off the tree branch you're standing on!

Moly solves both with a 4-step ritual:
1. **Eviction Notice (`cancelled = true`)**: `kill <id>` marks the task cancelled, wakes it from sleep/IPC, and boosts its priority.
2. **Tidy Up**: The task unwinds cleanly, running every Rust `Drop` destructor (**0-byte leak**).
3. **Leave a Will & Raise a Flag**: It marks itself `Terminated`, raises `NEED_REAP = true`, and yields immediately without touching its own stack.
4. **Deferred Burial (`reap_terminated`)**: The next living task (`ps` / `spawn` / `kill`) sees the flag raised and safely frees the terminated task's stack back into the heap!

---

## 🎃 Why "Moly"?

Many open-source operating systems carry a bit of personal charm — Linux has Tux the penguin, Rust has Ferris the crab, Plan 9 has Glenda the bunny.

**Moly** is named after an original character created by the author years ago: a quiet, deadpan little girl wearing a tiny pumpkin hairpin 🎃 and an oversized maid outfit — calm on the outside, meticulous while baking pumpkin pie, yet quietly proud when praised. Looking back at Moly OS v1.0.0, the kernel turned out to mirror her personality to a tee: minimal, deadpan, uncompromisingly tidy, yet effortlessly commanding multiple CPU architectures and native wireless silicon.

In three words: **Cute, Free, Powerful. 🎃**
