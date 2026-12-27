//! Coalescing address-ordered free-list heap allocator for `no_std + alloc`.
//!
//! Uses `Option<NonNull<FreeBlock>>` so `FreeBlock` is an exact power of two
//! (8 bytes on 32-bit MCUs like ESP32-C3, 16 bytes on 64-bit targets), ensuring
//! `align_up` bitmasking and block splitting are 100% lossless with zero stray
//! unfreeable fragments.

use core::alloc::{GlobalAlloc, Layout};
use core::mem::size_of;
use core::ptr::{null_mut, NonNull};

use crate::mm::HeapStats;
use crate::sync::IrqSpinLock;

const NODE_SIZE: usize = size_of::<FreeBlock>();
const NODE_ALIGN: usize = NODE_SIZE;

// Compile-time guard: bitmask `align_up` and lossless splitting require power-of-two NODE_SIZE.
const _: () = assert!(NODE_SIZE.is_power_of_two());

#[repr(C)]
struct FreeBlock {
    size: usize,
    next: Option<NonNull<FreeBlock>>,
}

struct FreeListInner {
    head: Option<NonNull<FreeBlock>>,
    start: usize,
    total_bytes: usize,
    used_bytes: usize,
    alloc_count: usize,
    free_count: usize,
}

unsafe impl Send for FreeListInner {}

#[inline]
const fn align_up(addr: usize, align: usize) -> usize {
    (addr + align - 1) & !(align - 1)
}

#[inline]
const fn normalized_size(size: usize) -> usize {
    let min = if size < NODE_SIZE { NODE_SIZE } else { size };
    align_up(min, NODE_ALIGN)
}

impl FreeListInner {
    const fn empty() -> Self {
        Self {
            head: None,
            start: 0,
            total_bytes: 0,
            used_bytes: 0,
            alloc_count: 0,
            free_count: 0,
        }
    }

    unsafe fn init(&mut self, heap_start: usize, heap_size: usize) {
        let aligned_start = align_up(heap_start, NODE_ALIGN);
        let lost = aligned_start.saturating_sub(heap_start);
        let usable = heap_size.saturating_sub(lost) & !(NODE_ALIGN - 1);

        self.start = aligned_start;
        self.total_bytes = usable;
        self.used_bytes = 0;
        self.alloc_count = 0;
        self.free_count = 0;

        if usable >= NODE_SIZE {
            let block = aligned_start as *mut FreeBlock;
            block.write(FreeBlock {
                size: usable,
                next: None,
            });
            self.head = NonNull::new(block);
        } else {
            self.head = None;
        }
    }

    unsafe fn alloc(&mut self, layout: Layout) -> *mut u8 {
        let req_align = layout.align().max(NODE_ALIGN);
        let req_size = normalized_size(layout.size());

        let mut prev: Option<NonNull<FreeBlock>> = None;
        let mut curr = self.head;

        while let Some(block_nn) = curr {
            let block_ptr = block_nn.as_ptr();
            let block_start = block_ptr as usize;
            let block_size = (*block_ptr).size;
            let block_end = block_start + block_size;

            let mut alloc_start = align_up(block_start, req_align);
            if alloc_start > block_start && (alloc_start - block_start) < NODE_SIZE {
                alloc_start = align_up(block_start + NODE_SIZE, req_align);
            }

            let alloc_end = match alloc_start.checked_add(req_size) {
                Some(end) => end,
                None => return null_mut(),
            };

            if alloc_end <= block_end {
                let next_after = (*block_ptr).next;
                let suffix_size = block_end - alloc_end;

                let tail_node = if suffix_size >= NODE_SIZE {
                    let tail_ptr = alloc_end as *mut FreeBlock;
                    tail_ptr.write(FreeBlock {
                        size: suffix_size,
                        next: next_after,
                    });
                    NonNull::new(tail_ptr)
                } else {
                    next_after
                };

                let consumed = if suffix_size >= NODE_SIZE {
                    req_size
                } else {
                    req_size + suffix_size
                };

                if alloc_start > block_start {
                    (*block_ptr).size = alloc_start - block_start;
                    (*block_ptr).next = tail_node;
                } else {
                    match prev {
                        Some(p) => (*p.as_ptr()).next = tail_node,
                        None => self.head = tail_node,
                    }
                }

                self.used_bytes += consumed;
                self.alloc_count += 1;
                return alloc_start as *mut u8;
            }

            prev = Some(block_nn);
            curr = (*block_ptr).next;
        }

        null_mut()
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8, layout: Layout) {
        if ptr.is_null() {
            return;
        }

        let addr = ptr as usize;
        let size = normalized_size(layout.size());

        let mut prev: Option<NonNull<FreeBlock>> = None;
        let mut curr = self.head;

        while let Some(node_nn) = curr {
            if (node_nn.as_ptr() as usize) > addr {
                break;
            }
            prev = Some(node_nn);
            curr = (*node_nn.as_ptr()).next;
        }

        let new_ptr = addr as *mut FreeBlock;
        new_ptr.write(FreeBlock { size, next: curr });
        let new_nn = NonNull::new_unchecked(new_ptr);

        match prev {
            Some(p) => (*p.as_ptr()).next = Some(new_nn),
            None => self.head = Some(new_nn),
        }

        if let Some(next_nn) = (*new_ptr).next {
            let next_ptr = next_nn.as_ptr();
            if (new_ptr as usize) + (*new_ptr).size == (next_ptr as usize) {
                (*new_ptr).size += (*next_ptr).size;
                (*new_ptr).next = (*next_ptr).next;
            }
        }

        if let Some(prev_nn) = prev {
            let prev_ptr = prev_nn.as_ptr();
            if (prev_ptr as usize) + (*prev_ptr).size == (new_ptr as usize) {
                (*prev_ptr).size += (*new_ptr).size;
                (*prev_ptr).next = (*new_ptr).next;
            }
        }

        self.used_bytes = self.used_bytes.saturating_sub(size);
        self.free_count += 1;
    }

    unsafe fn stats(&self) -> HeapStats {
        let mut free_bytes = 0usize;
        let mut free_blocks = 0usize;
        let mut curr = self.head;
        while let Some(node_nn) = curr {
            let node_ptr = node_nn.as_ptr();
            free_bytes += (*node_ptr).size;
            free_blocks += 1;
            curr = (*node_ptr).next;
        }
        HeapStats {
            start: self.start,
            total_bytes: self.total_bytes,
            used_bytes: self.total_bytes.saturating_sub(free_bytes),
            free_bytes,
            free_blocks,
            alloc_count: self.alloc_count,
            free_count: self.free_count,
        }
    }
}

struct MolyAllocator {
    inner: IrqSpinLock<FreeListInner>,
}

impl MolyAllocator {
    const fn new() -> Self {
        Self {
            inner: IrqSpinLock::new(FreeListInner::empty()),
        }
    }
}

unsafe impl GlobalAlloc for MolyAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.inner.lock().alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        self.inner.lock().dealloc(ptr, layout)
    }
}

#[global_allocator]
static ALLOCATOR: MolyAllocator = MolyAllocator::new();

pub unsafe fn init(heap_start: usize, heap_size: usize) {
    ALLOCATOR.inner.lock().init(heap_start, heap_size);
}

pub fn stats() -> HeapStats {
    let guard = ALLOCATOR.inner.lock();
    unsafe { guard.stats() }
}
