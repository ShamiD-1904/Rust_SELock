//! In-place shared-to-exclusive upgrade (`try_upgrade` / `upgrade_release`) for `InitialSeLock`.
//!
//! Faithfully models the initial protocol's global `U` flag (`__atomic_exchange_n`),
//! where one reader wins `U` and drains peer readers while competing readers drop
//! their `R[core]` slot and return `false`.

use crate::{
    se_lock::InitialSeLock,
    sync::{
        atomic::Ordering,
        kernel_env::{spin_wait_step, SpinWaitHook},
    },
};

impl<T, const N: usize> InitialSeLock<T, N> {
    /// Attempts an in-place upgrade from shared (reader) to exclusive (writer) mode.
    ///
    /// Prerequisites: `core` currently holds `R[core] == true`.
    /// - Returns `true` if `core` claimed `u_flag` and drained all other `R[i]` slots.
    /// - Returns `false` if another core already claimed `u_flag`; clears `R[core] = false`
    ///   so the upgrade winner does not deadlock, requiring the caller to fall back to
    ///   `exclusive_acquire`.
    pub fn try_upgrade<H: SpinWaitHook>(&self, core: usize, hook: &mut H) -> bool {
        debug_assert!(core < N, "core index out of bounds");
        debug_assert!(self.is_reader_active(core), "core must hold shared lock before upgrading");

        let prev_u = self.u_flag.swap(true, Ordering::AcqRel);
        if !prev_u {
            // Winner retains `R[core] == true` and drains all other per-core reader slots.
            for peer in 0..N {
                if peer != core {
                    while self.readers[peer].load(Ordering::Acquire) {
                        spin_wait_step(hook);
                    }
                }
            }
            true
        } else {
            // Loser drops its reader presence so the winner can proceed without deadlock.
            self.readers[core].store(false, Ordering::Release);
            false
        }
    }

    /// Releases an upgraded exclusive hold, clearing `u_flag` and `R[core]`.
    #[inline(always)]
    pub fn upgrade_release(&self, core: usize) {
        debug_assert!(core < N, "core index out of bounds");
        debug_assert!(self.is_upgrade_active(), "u_flag must be active on upgrade_release");

        self.u_flag.store(false, Ordering::Release);
        self.readers[core].store(false, Ordering::Release);
    }

    /// Executes `f` with a mutable reference to the protected data while `core` holds
    /// exclusive access (either via `try_upgrade` or `exclusive_acquire`).
    ///
    /// # Safety
    /// Caller must hold exclusive ownership of the lock and release it before returning.
    #[inline(always)]
    pub unsafe fn write_unchecked<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        #[cfg(loom)]
        {
            self.data.with_mut(|ptr| unsafe { f(&mut *ptr) })
        }

        #[cfg(not(loom))]
        {
            let ptr = self.data.get();
            unsafe { f(&mut *ptr) }
        }
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;
    use crate::sync::kernel_env::NoOpSpinHook;
    use std::sync::{Arc, Barrier};
    use std::thread;

    #[test]
    fn single_reader_wins_upgrade_and_loser_drops_slot() {
        const CORES: usize = 2;
        let lock = Arc::new(InitialSeLock::<u64, CORES>::new(10));
        let barrier = Arc::new(Barrier::new(CORES));

        let mut handles = Vec::new();
        for core in 0..CORES {
            let lock_ref = Arc::clone(&lock);
            let barrier_ref = Arc::clone(&barrier);

            handles.push(thread::spawn(move || {
                let mut hook = NoOpSpinHook;
                lock_ref.shared_acquire(core);
                barrier_ref.wait();

                let won = lock_ref.try_upgrade(core, &mut hook);
                if won {
                    unsafe {
                        lock_ref.write_unchecked(|val| *val += 5);
                    }
                    lock_ref.upgrade_release(core);
                } else {
                    assert!(!lock_ref.is_reader_active(core));
                }
                won
            }));
        }

        let results: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|&&w| w).count(), 1);
        assert!(!lock.is_upgrade_active());
        assert!(!lock.is_reader_active(0));
        assert!(!lock.is_reader_active(1));

        lock.shared_acquire(0);
        let final_val = unsafe { lock.read_unchecked(0, |v| *v) };
        lock.shared_release(0);
        assert_eq!(final_val, 15);
    }
}