# How Moly OS Works: The 5 Hearts Explained in 3 Minutes

> **What is Moly OS?** A bare-metal, cross-architecture preemptive IoT operating system written in pure `no_std` Rust.  
> Instead of burying you in 50 pages of textbook jargon, here is the core architecture of **Moly OS v1.5.1** explained through **5 intuitive mental models** — each anchored directly to the real kernel source code.

---

## 🫀 Heart #1: The Time Magician & The "Police Raid" Rule

*Source: [`crates/moly-core/src/task/mod.rs`](../crates/moly-core/src/task/mod.rs) · [`crates/moly-core/src/sync.rs`](../crates/moly-core/src/sync.rs) · [`crates/moly-arch-riscv32/src/trap.rs`](../crates/moly-arch-riscv32/src/trap.rs) · [`crates/moly-arch-arm-cm/src/lib.rs`](../crates/moly-arch-arm-cm/src/lib.rs)*

### 1. How Does One CPU Core Run Ten Tasks "At Once"? — Scratchpads & Forged Crime Scenes
A single-core microcontroller has zero true parallelism. The CPU is a literal-minded worker holding only one set of registers at a time.

Moly OS creates hard real-time concurrency with four clean mechanics:
- **Private Scratchpads (`TaskControlBlock` + Stack)**: Every task gets an ID card and its own heap-allocated stack.
- **1000 Hz Context Switching**: Every **1 millisecond**, a hardware timer interrupts the CPU. Moly freezes Task A by copying all of its registers onto Task A's stack, swaps the stack pointer `SP` to Task B's stack in **one instruction**, and pours Task B's registers back into the CPU.
- **Forging a Crime Scene (`init_task_stack`)**: How do you start a brand-new task that has never run before? You **fake a trap frame** at the top of its fresh stack so it looks *identical* to a task that was just paused by an interrupt! The CPU can't tell the difference and jumps straight into the new task via the exact same restore path.
- **Canary in the Coal Mine (`0xA5`)**: Every fresh stack is painted bottom-to-top with the magic byte `0xA5`. Checking how many untouched `0xA5` bytes remain at the bottom gives exact historical peak stack usage (`ps`) with **zero runtime overhead**.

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

Everything above those 4 labels lives in chip-agnostic pure Rust ([`crates/moly-net`](../crates/moly-net/src/lib.rs)): **`smoltcp` TCP/IP, DHCPv4, DNS, UDP, HTTP/1.1, SNTP time sync, MQTT 3.1.1, and 200 ms cable-free LAN OTA**. Write it once, reuse it unchanged on every networked board forever.

---

## 🫀 Heart #3: The Hardware "Onboarding Form", Customs Gate & Modular Features

*Source: [`crates/moly-core/src/hal.rs`](../crates/moly-core/src/hal.rs) · [`crates/moly-core/Cargo.toml`](../crates/moly-core/Cargo.toml) · [`check-arch.sh`](../check-arch.sh) · [`boards/`](../boards/)*

### 1. The "13 Mandatory + 11 Optional" Onboarding Checklist (`HAL v1`)
Porting Moly OS to a new microcontroller works like handing a new hire a standardized **onboarding checklist (`BoardOps`)**:
- **13 Mandatory Vital Signs**: Board info, heap range, 6 CPU arch hooks, microsecond clock, RNG, UART0 RX/TX, and reboot. Fill in just these 13 entries (~250–320 lines of Rust) and **the full 1000 Hz preemptive kernel boots immediately**.
- **11 Optional Peripheral Checkboxes (`Option<&'static ...Ops>`)**: GPIO, UART1, SPI, PWM, I2C, ADC, Flash, Watchdog, Wireless, Power Management (`PowerOps`), and Dual-Slot A/B Kernel OTA (`OtaOps`). Have the silicon? Check the box (`Some(...)`). Don't have it? Honestly put `None`.
- **Graceful Degradation (Zero `#ifdef` Hell)**: Run `wifi scan` on a board without Wi-Fi (like ARM Cortex-M3 or SiFive U540) and Moly calmly replies `Wi-Fi unsupported on this board` — no crash, no compile-time macro soup.

### 2. Automated Customs Inspection + Modular Cargo `[features]` (`28.7 KiB` Bare Kernel)
- **26-Check Customs Gate ([`check-arch.sh`](../check-arch.sh))**: Every commit is scanned in CI; leaking an `esp32` dependency, raw chip register address, non-English kernel log, or secret fails the build in 3 seconds.
- **Opt-In Runtime Modules (`v1.3.0`)**: `moly-core` decouples the ~3,500-line microkernel from upper interactive runtimes via `default = ["shell", "repl", "mapp"]` (enforced in CI):
  - **Full Dev Edition**: `218.2 KiB` `.text` on ARM Cortex-M3
  - **Headless `.mapp` Production Node** (`--no-default-features --features mapp`): **`88.5 KiB`**
  - **Bare Microkernel** (`--no-default-features`): **`28.7 KiB`** — upper features can grow endlessly without ever bloating the kernel heart.

---

## 🫀 Heart #4: Power-Loss Cabinets, OCD Heap Sweeping & Polite Eviction

*Source: [`crates/moly-core/src/fs.rs`](../crates/moly-core/src/fs.rs) · [`crates/moly-core/src/mm/heap.rs`](../crates/moly-core/src/mm/heap.rs) · [`crates/moly-core/src/task/mod.rs`](../crates/moly-core/src/task/mod.rs)*

To survive months unattended in a real lab or warehouse — even if someone kicks out the power cord mid-write — Moly relies on three survival mechanisms:

### 1. Multi-Slot Copy-on-Write Cabinets (`MolyFS v2`)
SPI Flash cannot overwrite bytes in place; you must erase an entire 4 KiB sector before rewriting. Overwriting in place risks wiping your file if power drops halfway.

`MolyFS v2` divides 1 MiB of Flash into **64 × 16 KiB lockers** and supports **`1..=4` contiguous multi-slot extents** (up to **`64 KiB`** per file — small scripts consume only 1 slot while heavy Rust `.mapp` binaries or CSV logs span up to 4 slots). Using a full 64-slot occupancy bitmap and 4 KiB streaming buffers (only **4 KiB** peak scratch RAM!), it strictly obeys a 3-step commit:
> **Claim a disjoint contiguous free run → stream payload sectors first, stamp the 128-byte CRC32 header seal (`seq + 1`) LAST → only invalidate all slots of the old extent AFTER the new seal commits.**

Pull the plug at *any* microsecond: before the seal lands, boot ignores the incomplete extent and the **old file remains 100% intact**; after the seal lands, a 3-pass descending-`seq` mount **automatically keeps the newer commit and reclaims all stale slots**.

### 2. Byte-Exact OCD Heap Sweeping (Coalescing Free-List)
MCUs have no virtual memory (MMU). Without coalescing, repeated allocations shatter RAM into unusable tiny holes.  
Moly's global allocator keeps all free blocks strictly sorted by physical address. On every `dealloc`, it checks both neighbors down to the exact byte (`prev_addr + prev_size == cur_addr`) and **immediately merges adjacent free chunks back into one contiguous block**. Result: **0-byte leaks and zero fragmentation drift** across repeated spawn/kill stress tests (`mem test`).

### 3. Polite Eviction & The Graveyard Flag (Zero-Leak Task Teardown)
Killing a running task faces two classic OS paradoxes:
- **Hard-killing leaks garbage**: Deleting a task mid-flight skips Rust's `Drop` destructors, leaking every heap string or buffer it held.
- **A task cannot bury itself**: The `dealloc` call freeing the task's stack is *currently running on that very stack* — you can't saw off the tree branch you're standing on!

Moly solves both with a 4-step ritual:
1. **Eviction Notice (`cancelled = true`)**: `kill <id>` marks the task cancelled, wakes it from sleep/IPC, and boosts its priority.
2. **Tidy Up**: The task unwinds cleanly, running every Rust `Drop` destructor (**0-byte leak**).
3. **Leave a Will & Raise a Flag**: It marks itself `Terminated`, raises `NEED_REAP = true`, and yields immediately without touching its own stack.
4. **Deferred Burial (`reap_terminated`)**: The next living task (`idle` / `ps` / `spawn` / `kill`) sees the flag raised and safely frees the terminated task's stack back into the heap.

---

## 🫀 Heart #5: The Universal Game Cartridge & Pocket Virtual Console (Wasm32 `.mapp` Sandbox)

*Source: [`crates/moly-core/src/mapp/`](../crates/moly-core/src/mapp/) · [`crates/moly-sdk/src/lib.rs`](../crates/moly-sdk/src/lib.rs) · [`tools/moly-cli/moly.py`](../tools/moly-cli/moly.py)*

Lightweight `.moly` scripts work like `.sh` glue scripts on Linux — great for quick hardware poking, but too small for heavy protocols or `crates.io` libraries. Yet you can't stuff the multi-hundred-MB `rustc` compiler inside a microcontroller; and if you compile native machine code on your PC instead, you end up with **a Nintendo cartridge that won't fit an Xbox or PS5** — locked to one CPU architecture, and one bad pointer away from crashing the whole board.

Moly OS's 5th heart solves this by building a **zero-dependency, pocket-sized pure `no_std` Rust virtual console** straight from the WebAssembly (`Wasm32`) 1.0 specification:

### 1. One Universal Cartridge Across Every Console
`Wasm32` is essentially a worldwide blueprint for a minimal virtual CPU whose instruction stream doesn't care about hardware registers.
- You write **100% standard `#![no_std] #![forbid(unsafe_code)]` Rust** on your PC (using [`moly-sdk`](../crates/moly-sdk/src/lib.rs) and [`moly-cli`](../tools/moly-cli/moly.py) with full `rustc` type checking and optimization) and compile it in ~1 second into a compact 4–9 KiB `.mapp` cartridge.
- Every target host (**ESP32-C3, ARM Cortex-M3/M4/M33, 64-bit SiFive U540**, and every future `HAL v1` board) runs the exact same tiny pure-Rust virtual console plugged directly into Heart #3's `HAL v1` — **drop the exact same `.mapp` cartridge onto any chip with zero kernel reflashing and it just runs!**
- **Auto-Adapting Multi-MCU Roles (`board::caps()`)**: Drop the identical `mesh_node.mapp` onto a heterogeneous cluster — Wi-Fi-equipped boards automatically assume the `GATEWAY` role, while non-Wi-Fi boards act as `WORKER` nodes collaborating over `MolyLink` / `uart1`.

### 2. A Plain `Vec<u8>` as Fake Memory — Safe Cartridge Eject, Never Bricks the Board
How do you isolate untrusted apps on a microcontroller with **no hardware MMU**?
- The virtual console hands each cartridge a **lazily-grown plain byte array (`Vec<u8>`, growing in 1 KiB steps — typically only ~9 KiB real RAM, hard-capped at 48 KiB)** as its entire universe of memory, and the Wasm32 instruction set physically has *no* instructions to touch hardware registers or disable interrupts.
- Every memory read/write and every host API call (`moly_gpio_set`, `moly_mqtt_pub`, etc.) is bounds-checked before reaching `HAL v1`. Even a deliberate `panic!()`, out-of-bounds access, divide-by-zero, or infinite loop (polled every 256 branch steps against `cancelled`) cleanly raises a `Trap` and **ejects the cartridge in ~1 ms with 0-byte kernel leak** — while the 1000 Hz scheduler, Wi-Fi/TLS/BLE, and sibling tasks keep humming untouched.
- *(Because typical 10–100 Hz IoT MCUs spend ~99% of their cycles idle sleeping anyway, trading a sliver of spare CPU headroom for MMU-free crash isolation, 200 ms hot-swapping, and cross-ISA portability is a massive net win.)*
