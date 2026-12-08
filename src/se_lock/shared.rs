//! Shared-mode (reader) acquisition and release for `InitialSeLock`.
//!
//! Faithfully models the initial protocol where readers advertise presence via
//! `R[core] = true` without checking `W` or `U`, allowing Loom to prove the
//! resulting mutual-exclusion violation in Phase 11.

use crate::{
    se_lock::InitialSeLock,
    sync::atomic::Ordering,
};

impl<T, const N: usize> InitialSeLock<T, N> {
    /// Acquires shared (reader) access for `core` using the initial protocol.
    ///
    /// Sets `R[core] = true` without checking `w_flag` or `u_flag`.
    #[inline(always)]
    pub fn shared_acquire(&self, core: usize) {
        debug_assert!(core < N, "core index out of bounds");
        self.readers[core].store(true, Ordering::Release);
    }

    /// Releases shared (reader) access for `core`.
    ///
    /// Uses `Ordering::Release` so all critical-section reads complete before
    /// any spinning writer or upgrader observes `R[core] == false`.
    #[inline(always)]
    pub fn shared_release(&self, core: usize) {
        debug_assert!(core < N, "core index out of bounds");
        self.readers[core].store(false, Ordering::Release);
    }

    /// Executes `f` with a shared reference to the protected data while `core`
    /// holds a shared lock.
    ///
    /// # Safety
    /// Caller must have called `shared_acquire(core)` and not yet called `shared_release(core)`.
    #[inline(always)]
    pub unsafe fn read_unchecked<R>(&self, core: usize, f: impl FnOnce(&T) -> R) -> R {
        debug_assert!(core < N, "core index out of bounds");
        debug_assert!(self.is_reader_active(core), "core does not hold shared lock");

        #[cfg(loom)]
        {
            self.data.with(|ptr| unsafe { f(&*ptr) })
        }

        #[cfg(not(loom))]
        {
            let ptr = self.data.get();
            unsafe { f(&*ptr) }
        }
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use std::thread;

    #[test]
    fn concurrent_readers_enter_and_release_independently() {
        const CORES: usize = 4;
        let lock = Arc::new(InitialSeLock::<u64, CORES>::new(42));
        let barrier = Arc::new(Barrier::new(CORES));

        let mut handles = Vec::new();
        for core in 0..CORES {
            let lock_ref = Arc::clone(&lock);
            let barrier_ref = Arc::clone(&barrier);

            handles.push(thread::spawn(move || {
                lock_ref.shared_acquire(core);
                assert!(lock_ref.is_reader_active(core));

                // Hold shared access simultaneously across all 4 cores
                barrier_ref.wait();
                let val = unsafe { lock_ref.read_unchecked(core, |v| *v) };
                assert_eq!(val, 42);
                barrier_ref.wait();

                lock_ref.shared_release(core);
                assert!(!lock_ref.is_reader_active(core));
            }));
        }

        for h in handles {
            h.join().unwrap();
        }
    }
}