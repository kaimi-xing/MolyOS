# How Moly OS Works: The 5 Hearts in Plain Human Language

> **Before you dive in**: This page exists for one job — making bare-metal OS architecture **click in 3 minutes** using vivid mental models, with the real kernel mechanism anchored in parentheses.  
> Looking for exact byte budgets, memory tables, wire specs, and porting ABIs? Head straight to the **[Developer & Porting Guide](DEVELOPER_GUIDE_EN.md)** and **[HAL Porting Guide](../HAL_PORTING_GUIDE.md)**.

---

## 🫀 Heart #1: The Single-Core Illusionist & The "Police Raid" Rule

*Source: [`crates/moly-core/src/task/mod.rs`](../crates/moly-core/src/task/mod.rs) · [`crates/moly-core/src/sync.rs`](../crates/moly-core/src/sync.rs) · [`crates/moly-arch-*`](../crates/)*

### 1. How Does One Core Do Ten Things "At Once"? — Scratchpads & Forged Crime Scenes
A single-core microcontroller has zero true parallelism. The CPU is a literal-minded, unintelligent workhorse that executes one instruction at a time.

Moly OS pulls off real-time concurrency with three blunt tricks:
- **ID Cards & Private Scratchpads**: Every task gets an ID card (`TaskControlBlock`) and its own scratchpad (private stack). Every millisecond (`1000 Hz` timer), Moly yells *"Freeze!"*, copies Task A's brain onto A's scratchpad, and flips the CPU's eyes to Task B's scratchpad in **one instruction** — switch fast enough and ten things look simultaneous.
- **Forging a Crime Scene (`init_task_stack`)**: How do you start a brand-new task that has never run before? You **fake a "just got paused by an interrupt" frame** at the top of its blank scratchpad! The literal-minded CPU can't tell it's staged and restores right into the new task smoothly.
- **Canary in the Coal Mine (`0xA5` Stack Watermark)**: Every fresh scratchpad is painted bottom-to-top with magic byte `0xA5`. Just like miners carrying a canary underground to test for gas, counting how many live `0xA5` bytes survive at the bottom tells you the exact peak stack depth (`ps`) with zero runtime overhead.

### 2. How Can a Single Core Deadlock? — Police Raids & Bolting the Door
A hardware interrupt (ISR) — like a byte arriving on UART — is not a polite neighbor knocking on your door. Think of it as **the police kicking your door off its hinges yelling *"Nobody move!"*** — Task A freezes on the spot and literally cannot twitch a muscle until the police leave.

Now suppose Task A and the police share one UART buffer (`RX_RING`) guarded by **the only key in the room (a spinlock)**:
- If Task A is holding the key when the police kick the door in, pin A to the floor, and bark *"Hand over the key or we're not leaving!"* — **the police wait for A, and A is pinned down by the police → instant eternal deadlock.**
- **Moly's Iron Rule (`IrqSpinLock`)**:
  > Before touching shared state: **bolt the door FIRST (disable IRQs) → grab the key → finish fast → put the key back FIRST (unlock) → unbolt the door LAST (re-enable IRQs)!**
  >
  > If the police knock while the door is bolted, they wait impatiently outside in the hardware queue (*Pending IRQ*). The nanosecond Task A puts the key back and unbolts the door, **the police wave their search warrant, shove past waiting Tasks B, C, and D no matter how high their software priority is, snatch the key first, kick in the door, and raid the scene (hardware IRQ preemption)** — fast, ruthless, and 100% deadlock-free!  
  > *(Real war story: porting to ARM Cortex-M3 actually caught a live "police-in-your-face deadlock" when we unbolted the door 2 instructions before dropping the key — so we welded `compiler_fence(SeqCst)` door-bolts across every architecture.)*

### 3. Why Does One Kernel Run on Multiple CPU Architectures?
Because the generic kernel (`moly-core`) never touches raw CPU internals — it abstracts **the act of swapping scratchpad pointers itself**. Whether the silicon underneath is 32-bit RISC-V, ARM Cortex-M, or 64-bit RISC-V, the arch layer honors one sentence: *"Hand me the old scratchpad pointer; I'll hand back the next one."*

---

## 🫀 Heart #2: The Truman Show for Radio Operators & The Bossy Tagging Machine

*Source: [`crates/moly-osal/src/lib.rs`](../crates/moly-osal/src/lib.rs) · [`boards/esp32c3/src/radio/compat.rs`](../boards/esp32c3/src/radio/compat.rs) · [`crates/moly-net/src/lib.rs`](../crates/moly-net/src/lib.rs)*

### 1. Fooling the Closed-Source "Radio Operator" (`moly-osal`)
You can blink LEDs straight from a datasheet, but 2.4 GHz Wi-Fi and BLE 5.0 RF calibration and WPA2/WPA3 handshakes live inside the chipmaker's **closed-source `.a` binary blobs**.

Think of those blobs as a **specialized Radio Operator** who only knows how to run his own radio rig and **has zero clue who is commanding him from outside** — his ears only recognize factory-hardcoded FreeRTOS-style C orders (`malloc`, semaphores, mutexes, queues, timers).
- Normally, keeping him happy means hauling an entire FreeRTOS army base into your microcontroller;
- Moly OS builds a tiny pure-Rust **"Truman Show" fake army base (`moly-osal`)** wrapped in a thin **renaming adapter (`compat.rs`)** — every time the Radio Operator shouts a FreeRTOS order, Moly's own Rust scheduler and heap answer seamlessly. **Zero FreeRTOS, and the Radio Operator dies convinced he's still living inside FreeRTOS!**

### 2. Not a Cable — A Bossy 4-Label Tagging Machine (`LinkOps` → `moly-net`)
Good news: almost every Wi-Fi and Ethernet radio operator on Earth spits out the **exact same global shipping box** — an **IEEE 802.3 Ethernet frame**.  
Bad news: every vendor slaps wildly different shipping labels and function names onto that box.

So Moly squats right next to the boxes with a **bossy 4-label tagging machine (`LinkOps`)**:
> **Relying on complete trust that the box inside is a standard Ethernet frame**, it ignores whatever quirky vendor name was printed on it and slaps on **4 standard Moly labels**:
> 1. `is_link_up()` — Is the link alive?
> 2. `mac_addr()` — What is your hardware MAC?
> 3. `pop_rx_frame()` — Hand me one incoming standard box
> 4. `tx_frame(frame)` — Ship out this standard box

Everything above those 4 labels lives in chip-agnostic pure Rust ([`moly-net`](../crates/moly-net/src/lib.rs)): TCP/IP, HTTP/HTTPS, and MQTT (basically a "group chat for IoT microcontrollers"). Write it once, swap chips without changing a single line.

---

## 🫀 Heart #3: The Maxed-Out Blank Survey Form & Ruthless Customs Gate

*Source: [`crates/moly-core/src/hal.rs`](../crates/moly-core/src/hal.rs) · [`crates/moly-core/Cargo.toml`](../crates/moly-core/Cargo.toml) · [`check-arch.sh`](../check-arch.sh) · [`boards/`](../boards/)*

### 1. The Maxed-Out Blank Onboarding Survey (`HAL v1` / `BoardOps`)
Why does porting Moly OS to a brand-new chip only take a few hundred lines of Rust? Because the kernel pre-printed a frozen **survey form (`BoardOps`)** designed for a **fully maxed-out dream chip**:
- **Mandatory Vital Signs**: Who are you, where is RAM, how do you swap tasks, clock, console UART, reboot — fill these out and the full multitasking kernel boots immediately.
- **Optional Luxury Slots (`Option`)**: Pre-reserved checkboxes for Wi-Fi, BLE, GPIO, SPI, I2C, ADC, Flash, Watchdog, Sleep, and Dual-Slot OTA.

When a new chip walks through the door, it **introduces itself and checks off what it actually owns**: got the hardware? Check the box (`Some`). Don't have it? Honestly leave it blank (`None`).  
Run `wifi scan` on a board with no radio? Moly calmly replies *"unsupported on this board"* — no crash, no `#ifdef` macro soup.

### 2. Ruthless Customs Inspection + Snap-Off Lego Bricks
- **Automated Customs Gate ([`check-arch.sh`](../check-arch.sh))**: Every commit passes through an automated customs scanner; try smuggling even one chip-specific dependency or raw register address into the generic kernel and the gate slams shut.
- **Snap-Off Lego Features (Cargo `[features]`)**: Interactive shells, REPLs, and the Wasm sandbox are opt-in Lego bricks — pop them off for headless production nodes and the core microkernel stays featherweight forever.

---

## 🫀 Heart #4: Power-Safe Lockers, OCD Sweeping & "Write Your Will, Raise a Flag, Wait for Burial"

*Source: [`crates/moly-core/src/fs.rs`](../crates/moly-core/src/fs.rs) · [`crates/moly-core/src/mm/heap.rs`](../crates/moly-core/src/mm/heap.rs) · [`crates/moly-core/src/task/mod.rs`](../crates/moly-core/src/task/mod.rs)*

### 1. Kick-the-Cord-Proof Lockers (`MolyFS v2` Copy-on-Write)
Flash storage has an obnoxious rule: you have to erase a whole block blank before writing anything new. Overwrite a file in place and get your power cord kicked halfway through, and both the old and new versions vanish into thin air.

Moly's iron rule:
> **Claim empty lockers first → write the entire new file → slap on a tamper-proof seal (CRC32 + higher version number) LAST → only demolish the old lockers AFTER the new seal sticks!**

Yank the power at *any* microsecond: if the seal didn't land, boot ignores the half-written draft and the **old file stays 100% intact**; if the seal landed right before demolition, boot picks the higher version number and sweeps away the old lockers automatically.

### 2. Byte-Exact OCD Sweeping (Address-Sorted Coalescing Heap)
MCUs have no virtual memory (MMU), so long-running heaps shatter into useless swiss-cheese holes.

Moly's memory housekeeper has **extreme OCD**: every free lot is lined up strictly by street address, and the instant anyone moves out (`dealloc`), it checks both neighbors — **if two free lots touch with zero gap (down to the exact byte, `prev_addr + prev_size == cur_addr`), it immediately knocks down the wall between them and merges them into one giant lot.** Not a single byte wasted.

### 3. "Killing Is Easy, Cleaning Up the Body Is Hard" — Write Your Will & Raise a Flag (Zero-Leak Task Teardown)
Force-killing a running task runs headfirst into two classic OS paradoxes:
- **Shoot it dead on the spot → the rotting corpse leaks forever**: The task is clutching heap allocations; executing it mid-flight skips Rust's `Drop` cleanup. Passersby see *something* lying on that plot of RAM, can't tell if it's alive or dead, and walk around it forever — permanent memory leak.
- **A task cannot bury itself before dying**: The function trying to dig the grave and free the stack is *standing on that very stack* — you can't saw off the tree branch you're standing on!  
  *(Wild side note: you could build an assembly "woodchipper" and make dying tasks jump straight into it — that's actually how Go's `g0` stack-switch self-reap works! On bare-metal MCUs, though, building a custom woodchipper per CPU architecture and preventing two tasks from jumping in at once costs too much complexity and RAM.)*

So Moly lays down a bossy, dignified 4-step execution ritual:
1. **Serve the Eviction Notice**: Tell Task A *"Your time is up"* (`cancelled = true`, wake & priority-boost).
2. **Settle Its Affairs**: Task A unwinds cleanly and returns every heap asset it owns (all Rust `Drop` destructors run — **0-byte leak**).
3. **Write a Will & Raise a Little Flag**: Task A stamps itself `Terminated`, hoists a graveyard flag (`NEED_REAP = true`), and yields immediately without touching the ground under its own feet.
4. **Passersby Bury It Safely**: The next living task walking by sees the flag waving, confidently buries the corpse, and returns the entire stack plot straight back to the global heap!

---

## 🫀 Heart #5: Universal Game Cartridges & A Pocket Virtual Console (Wasm32 `.mapp` Sandbox)

*Source: [`crates/moly-core/src/mapp/`](../crates/moly-core/src/mapp/) · [`crates/moly-sdk/src/lib.rs`](../crates/moly-sdk/src/lib.rs) · [`tools/moly-cli/moly.py`](../tools/moly-cli/moly.py)*

### 1. Why Not Just Drop Native Binaries Onto the MCU? — Nintendo Cartridges Don't Fit a PS5
Serial scripts (`.moly`) act like Linux `.sh` glue scripts — awesome for quick hardware poking, not built for heavy protocols or `crates.io` libraries. Yet you obviously can't stuff the multi-hundred-MB `rustc` compiler inside a microcontroller.

Compile standard Rust into native machine code on your PC instead, and you immediately get **a Nintendo cartridge that won't fit an Xbox or PS5** — locked to one CPU architecture, and on an MMU-less MCU, one bad pointer bricks the whole board.

### 2. Hand-Building a Pocket Virtual Console Straight From the Spec (`Wasm32`)
`Wasm32` is basically an international *"Esperanto Spec Book for Universal Game Cartridges."* Instead of dragging a giant C runtime (like WAMR) onto a tiny chip, Moly hand-built a **pocket-sized, zero-dependency pure `no_std` Rust virtual console** containing only the instructions MCUs need — cartridges plug into the front, and a cable out the back plugs straight into Heart #3's `HAL v1` socket:
- Write standard `#![no_std]` Rust on your PC with full `rustc` type-checking and stamp out a tiny universal cartridge (`.mapp`) in ~1 second;
- **Drop the exact same `.mapp` cartridge onto ESP32, ARM, or 64-bit RISC-V with zero kernel reflashing and it just plays!**
- Cartridges can even peek at the host's survey form (`board::caps()`) and auto-pick their job: see Wi-Fi → become the cloud gateway boss; no Wi-Fi → become an edge worker node.

### 3. A Plain Byte Array as a Fake Universe — Safe Cartridge Eject, Never Fries the Motherboard
How do you contain misbehaving apps with **no hardware MMU**?
- The pocket console refuses to give cartridges real hardware memory. It hands each cartridge a **lazily-grown plain byte array (`Vec<u8>`)** as its entire fake universe, and the Wasm32 instruction set physically has *no buttons* to touch hardware registers or disable interrupts.
- Every byte read/write and every request to blink an LED or send MQTT passes strict boundary checks. Even a deliberate infinite loop, out-of-bounds write, or `panic!()` simply pops an error, **safely ejects the cartridge, and reclaims the entire array with 0-byte leak** — leaving the scheduler, Wi-Fi, BLE, and every sibling task completely untouched!

---

> Ready for the real benchmarks, memory numbers, and exact ABI contracts behind these metaphors? Check out the **[README](../README.md)**, **[User Guide](USER_GUIDE_EN.md)**, and **[Developer & Porting Guide](DEVELOPER_GUIDE_EN.md)**.
