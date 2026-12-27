//! Inter-Task Communication (IPC) named message queues for Moly OS.
//!
//! Enables decoupled producer/consumer IoT pipelines (e.g., sensor task ->
//! channel -> display/control/upload task) with zero busy-waiting: receivers
//! block in `TaskState::BlockedIpc` and wake immediately when a sender posts.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::hal;
use crate::sync::IrqSpinLock;
use crate::task;
use crate::time;

const MAX_CHANNELS: usize = 8;
const MAX_QUEUE_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcMsg {
    Int(i64),
    Str(String),
}

#[derive(Debug, Clone)]
pub struct ChannelInfo {
    pub name: String,
    pub queued: usize,
    pub total_sent: u64,
    pub dropped: u64,
}

struct Channel {
    name: String,
    queue: VecDeque<IpcMsg>,
    total_sent: u64,
    dropped: u64,
}

static CHANNELS: IrqSpinLock<Vec<Channel>> = IrqSpinLock::new(Vec::new());

/// Post a message to a named IPC channel (creating the channel if needed) and
/// immediately wake any tasks waiting on IPC.
pub fn send(topic: &str, msg: IpcMsg) -> Result<(), &'static str> {
    if topic.is_empty() || topic.len() > 24 {
        return Err("IPC topic name must be 1..24 chars");
    }

    {
        let mut list = CHANNELS.lock();
        if let Some(ch) = list.iter_mut().find(|c| c.name == topic) {
            if ch.queue.len() >= MAX_QUEUE_DEPTH {
                ch.dropped += 1;
                return Err("IPC channel queue full (max 16)");
            }
            ch.queue.push_back(msg);
            ch.total_sent += 1;
        } else {
            if list.len() >= MAX_CHANNELS {
                return Err("maximum IPC channel limit reached (8)");
            }
            let mut q = VecDeque::with_capacity(MAX_QUEUE_DEPTH);
            q.push_back(msg);
            list.push(Channel {
                name: String::from(topic),
                queue: q,
                total_sent: 1,
                dropped: 0,
            });
        }
    }

    task::wake_ipc_waiters();
    Ok(())
}

/// Non-blocking pop from a named IPC channel.
pub fn try_recv(topic: &str) -> Option<IpcMsg> {
    let mut list = CHANNELS.lock();
    list.iter_mut()
        .find(|c| c.name == topic)
        .and_then(|c| c.queue.pop_front())
}

/// Blocking receive from a named IPC channel up to `timeout_ms` (0 = non-blocking).
/// Sleeps with 0% CPU and wakes immediately when a sender posts or `Ctrl+C` fires.
pub fn recv(
    topic: &str,
    timeout_ms: u64,
    cancel: Option<&AtomicBool>,
) -> Result<Option<IpcMsg>, &'static str> {
    let deadline_us = time::now_us().saturating_add(timeout_ms.saturating_mul(1_000));

    loop {
        if let Some(flag) = cancel {
            if flag.load(Ordering::Acquire) {
                return Err("interrupted (Ctrl+C)");
            }
        }
        if task::is_current_cancelled() {
            return Err("task cancelled");
        }

        let saved = hal::irq_save_disable();
        let popped = {
            let mut list = CHANNELS.lock();
            list.iter_mut()
                .find(|c| c.name == topic)
                .and_then(|c| c.queue.pop_front())
        };
        if let Some(msg) = popped {
            hal::irq_restore(saved);
            return Ok(Some(msg));
        }

        let now = time::now_us();
        if timeout_ms == 0 || now >= deadline_us {
            hal::irq_restore(saved);
            return Ok(None);
        }

        // Slice wakeup cap to 20ms when cancelable so Ctrl+C stays snappy
        let wake_us = if cancel.is_some() {
            deadline_us.min(now.saturating_add(20_000))
        } else {
            deadline_us
        };

        task::block_current_ipc_locked(wake_us);
        hal::trigger_yield();
        hal::irq_restore(saved);
    }
}

/// List all active IPC channels and queue telemetry.
pub fn status() -> Vec<ChannelInfo> {
    let list = CHANNELS.lock();
    list.iter()
        .map(|c| ChannelInfo {
            name: c.name.clone(),
            queued: c.queue.len(),
            total_sent: c.total_sent,
            dropped: c.dropped,
        })
        .collect()
}
