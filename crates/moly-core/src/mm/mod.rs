//! Platform-independent memory management subsystem.

pub mod heap;

use crate::hal;

#[derive(Debug, Clone, Copy)]
pub struct HeapStats {
    pub start: usize,
    pub total_bytes: usize,
    pub used_bytes: usize,
    pub free_bytes: usize,
    pub free_blocks: usize,
    pub alloc_count: usize,
    pub free_count: usize,
}

/// Initialize the global kernel heap allocator from the board-provided RAM region.
pub fn init() {
    let (start, size) = hal::heap_region();
    unsafe {
        heap::init(start, size);
    }
}

/// Query real-time heap usage and coalescing stats.
pub fn stats() -> HeapStats {
    heap::stats()
}
