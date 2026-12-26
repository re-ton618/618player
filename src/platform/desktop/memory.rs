//! Linux with glibc: where the app's memory comes from, so that what covers
//! are decoded to goes back to the system and what the visualizer draws with
//! does not.
//!
//! Both are buffers of megabytes, and glibc tells neither from the other. A
//! cover's are large ones of Rust's, freed once and for all: each is a
//! mapping of its own ([`Memory`]), gone as it is freed. A frame's are GTK's,
//! freed and asked for again sixty times a second: they come from the heaps,
//! which keep room for them ([`settle`]). Given back each time, they would be
//! mapped, zeroed and unmapped for every frame, which took several times the
//! CPU of drawing it.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ptr;

/// The smallest allocation that is mapped by itself.
const LARGE: usize = 1024 * 1024;
/// What every mapping is aligned to, whatever the size of a page.
const ALIGNED: usize = 4096;

#[global_allocator]
static ALLOCATOR: Memory = Memory;

struct Memory;

/// Whether an allocation of `size` bytes is mapped: told by its layout
/// alone, so that freeing it asks the same.
fn mapped(size: usize, align: usize) -> bool {
    size >= LARGE && align <= ALIGNED
}

/// Sets glibc's heaps up. The sooner the better: a heap a thread has got
/// already is not taken from it.
pub(super) fn settle() {
    /// Heaps the threads share. Left to it, nearly every thread gets one,
    /// and each keeps the most it ever held.
    const HEAPS: libc::c_int = 2;
    /// What C asks for comes from a heap up to this size, the largest glibc
    /// takes: about a frame of the visualizer over a whole 4K window. A heap
    /// keeps two of them free at its end.
    const FROM_HEAP: libc::c_int = 32 * 1024 * 1024;
    const KEPT_FREE: libc::c_int = 64 * 1024 * 1024;

    for (parameter, value) in [
        (libc::M_ARENA_MAX, HEAPS),
        (libc::M_MMAP_THRESHOLD, FROM_HEAP),
        (libc::M_TRIM_THRESHOLD, KEPT_FREE),
    ] {
        // SAFETY: `mallopt` sets a parameter of the allocator under its lock.
        if unsafe { libc::mallopt(parameter, value) } == 0 {
            super::report_error("The allocator refused a setting");
        }
    }
}

/// Gives the system what is free in the heaps. For a thread that held many
/// small things as it ends: the next of its kind may get another heap, and
/// each heap would keep as much. What the visualizer draws with is mapped
/// anew once, with its next frame.
pub(super) fn give_back() {
    // SAFETY: takes each heap's lock, and no memory that is in use.
    unsafe { libc::malloc_trim(0) };
}

fn map(size: usize) -> *mut u8 {
    // SAFETY: a new private mapping, which touches no other memory.
    let memory = unsafe {
        libc::mmap(
            ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    or_null(memory)
}

fn or_null(memory: *mut libc::c_void) -> *mut u8 {
    if memory == libc::MAP_FAILED {
        ptr::null_mut()
    } else {
        memory.cast()
    }
}

// Never inlined: every place that allocates would carry both ways, 1.6 MB of
// the executable.
//
// SAFETY: `mapped` sends an allocation the same way each time, by the layout
// it was made with: to a mapping of its own, zeroed and page-aligned, or to
// `System`.
unsafe impl GlobalAlloc for Memory {
    #[inline(never)]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if mapped(layout.size(), layout.align()) {
            map(layout.size())
        } else {
            unsafe { System.alloc(layout) }
        }
    }

    #[inline(never)]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if mapped(layout.size(), layout.align()) {
            map(layout.size())
        } else {
            unsafe { System.alloc_zeroed(layout) }
        }
    }

    #[inline(never)]
    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        if mapped(layout.size(), layout.align()) {
            unsafe { libc::munmap(memory.cast(), layout.size()) };
        } else {
            unsafe { System.dealloc(memory, layout) }
        }
    }

    #[inline(never)]
    unsafe fn realloc(&self, memory: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        match (
            mapped(layout.size(), layout.align()),
            mapped(size, layout.align()),
        ) {
            (false, false) => unsafe { System.realloc(memory, layout, size) },
            (true, true) => or_null(unsafe {
                libc::mremap(memory.cast(), layout.size(), size, libc::MREMAP_MAYMOVE)
            }),
            _ => unsafe {
                let moved = self.alloc(Layout::from_size_align_unchecked(size, layout.align()));
                if !moved.is_null() {
                    ptr::copy_nonoverlapping(memory, moved, layout.size().min(size));
                    self.dealloc(memory, layout);
                }
                moved
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LARGE;

    #[test]
    fn what_a_buffer_holds_survives_growing_and_shrinking_across_the_limit() {
        let mut bytes: Vec<u8> = (0..=255).cycle().take(LARGE / 2).collect();
        let held = bytes.clone();
        for size in [LARGE - 1, LARGE, LARGE * 5 + 3, LARGE + 1] {
            bytes.reserve_exact(size - bytes.len());
            assert_eq!(bytes[..held.len()], held);
        }
        bytes.shrink_to_fit();
        assert_eq!(bytes, held);
        assert!(vec![0_u8; LARGE * 2].iter().all(|&byte| byte == 0));
    }
}
