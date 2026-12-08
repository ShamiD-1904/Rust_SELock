//! Per-processor Shared-Exclusive (SE) lock implementation.
//!
//! Phase 6 defines `InitialSeLock`, faithfully modeling the initial protocol layout
//! (per-core reader array `R[0..N-1]`, global writer flag `W`, global upgrade flag `U`,
//! and FIFO CLH writer queue) prior to formal counterexample extraction and refactoring.

pub mod queue;
pub mod shared;
pub mod upgrade;
pub mod exclusive;

use crate::{
    se_lock::queue::ClhQueueLock,
    sync::{
        atomic::{AtomicBool, Ordering, UnsafeCell},
        cache::CachePadded,
    },
};

/// Initial per-processor Shared-Exclusive (SE) lock parameterized over `N` cores.
pub struct InitialSeLock<T, const N: usize> {
    /// Per-core reader presence flags (`R[c]`), each isolated on its own 64-byte cache line.
    pub(crate) readers: [CachePadded<AtomicBool>; N],
    /// Global writer active flag (`W`), isolated on its own 64-byte cache line.
    pub(crate) w_flag: CachePadded<AtomicBool>,
    /// Global in-place upgrade flag (`U`), isolated on its own 64-byte cache line.
    pub(crate) u_flag: CachePadded<AtomicBool>,
    /// FIFO CLH queue serializing incoming exclusive writers.
    pub(crate) writer_queue: ClhQueueLock<N>,
    /// Kernel state protected by the lock.
    pub(crate) data: UnsafeCell<T>,
}

// SAFETY: `InitialSeLock` synchronizes concurrent access to `T` across cores.
unsafe impl<T: Send, const N: usize> Send for InitialSeLock<T, N> {}
unsafe impl<T: Send + Sync, const N: usize> Sync for InitialSeLock<T, N> {}

impl<T, const N: usize> InitialSeLock<T, N> {
    /// Creates a new unlocked `InitialSeLock` wrapping `initial`.
    pub fn new(initial: T) -> Self {
        assert!(N > 0, "InitialSeLock requires at least 1 core");
        Self {
            readers: core::array::from_fn(|_| CachePadded::new(AtomicBool::new(false))),
            w_flag: CachePadded::new(AtomicBool::new(false)),
            u_flag: CachePadded::new(AtomicBool::new(false)),
            writer_queue: ClhQueueLock::new(),
            data: UnsafeCell::new(initial),
        }
    }

    /// Returns `true` if core `core` currently advertises an active shared hold (`R[core] == 1`).
    #[inline(always)]
    pub fn is_reader_active(&self, core: usize) -> bool {
        debug_assert!(core < N, "core index out of bounds");
        self.readers[core].load(Ordering::Acquire)
    }

    /// Returns `true` if an exclusive writer currently holds or is draining the lock (`W == 1`).
    #[inline(always)]
    pub fn is_writer_active(&self) -> bool {
        self.w_flag.load(Ordering::Acquire)
    }

    /// Returns `true` if a reader has claimed the global upgrade flag (`U == 1`).
    #[inline(always)]
    pub fn is_upgrade_active(&self) -> bool {
        self.u_flag.load(Ordering::Acquire)
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;
    use crate::sync::cache::L1_CACHE_LINE_SIZE;

    #[test]
    fn initial_se_lock_layout_isolates_flags_across_40_cores() {
        let lock = InitialSeLock::<u64, 40>::new(0);

        assert!(!lock.is_writer_active());
        assert!(!lock.is_upgrade_active());
        for core in 0..40 {
            assert!(!lock.is_reader_active(core));
        }

        let w_addr = &lock.w_flag as *const _ as usize;
        let u_addr = &lock.u_flag as *const _ as usize;
        assert_eq!(w_addr % L1_CACHE_LINE_SIZE, 0);
        assert_eq!(u_addr % L1_CACHE_LINE_SIZE, 0);
        assert_ne!(w_addr, u_addr);

        for core in 0..40 {
            let r_addr = &lock.readers[core] as *const _ as usize;
            assert_eq!(r_addr % L1_CACHE_LINE_SIZE, 0);
            assert_ne!(r_addr, w_addr);
            assert_ne!(r_addr, u_addr);
        }
    }
}
