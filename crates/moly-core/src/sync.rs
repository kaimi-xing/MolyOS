//! Interrupt-safe synchronization primitives & fixed-size ring buffer.
//!
//! FROZEN PROTOCOL — `IrqSpinLock<T>` lock/unlock/IRQ-mask ordering is bounded
//! model-checked by `specs/tla/IrqSpinLock.tla` (both CAS and single-core NO_CAS
//! architectures, including nested lock acquisition). Any change to lock/unlock
//! or IRQ save/restore ordering MUST update and re-verify `specs/tla/verify.sh`.

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::hal;

/// A spinlock that masks local interrupts while held, guaranteeing deadlock-free
/// sharing between preemptible tasks and hardware ISRs.
pub struct IrqSpinLock<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

unsafe impl<T: Send> Sync for IrqSpinLock<T> {}
unsafe impl<T: Send> Send for IrqSpinLock<T> {}

pub struct IrqSpinLockGuard<'a, T> {
    lock: &'a IrqSpinLock<T>,
    saved_irq: usize,
}

impl<T> IrqSpinLock<T> {
    pub const fn new(data: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(data),
        }
    }

    #[inline]
    pub fn lock(&self) -> IrqSpinLockGuard<'_, T> {
        let saved_irq = hal::irq_save_disable();
        #[cfg(target_has_atomic = "8")]
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        #[cfg(not(target_has_atomic = "8"))]
        {
            // Single-core MCU without hardware CAS (e.g. ESP32-C3 rv32imc):
            // masking interrupts guarantees strict mutual exclusion.
            self.locked.store(true, Ordering::Relaxed);
        }
        IrqSpinLockGuard {
            lock: self,
            saved_irq,
        }
    }
}

impl<T> Deref for IrqSpinLockGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        unsafe { &*self.lock.data.get() }
    }
}

impl<T> DerefMut for IrqSpinLockGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T> Drop for IrqSpinLockGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
        hal::irq_restore(self.saved_irq);
    }
}

/// Zero-allocation byte ring buffer for IRQ-driven serial I/O.
pub struct RingBuffer<const N: usize> {
    buf: [u8; N],
    head: usize,
    tail: usize,
    count: usize,
    dropped: usize,
}

impl<const N: usize> RingBuffer<N> {
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            head: 0,
            tail: 0,
            count: 0,
            dropped: 0,
        }
    }

    pub fn push(&mut self, byte: u8) {
        if self.count == N {
            self.dropped += 1;
            return;
        }
        self.buf[self.head] = byte;
        self.head = (self.head + 1) % N;
        self.count += 1;
    }

    pub fn pop(&mut self) -> Option<u8> {
        if self.count == 0 {
            return None;
        }
        let b = self.buf[self.tail];
        self.tail = (self.tail + 1) % N;
        self.count -= 1;
        Some(b)
    }

    pub fn peek(&self) -> Option<u8> {
        if self.count == 0 {
            None
        } else {
            Some(self.buf[self.tail])
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn dropped(&self) -> usize {
        self.dropped
    }
}
