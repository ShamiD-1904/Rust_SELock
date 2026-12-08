//! Exclusive-mode (writer) acquisition and release for `InitialSeLock`.
//!
//! Serializes writers through the FIFO CLH queue, advertises `W = true`, issues a
//! Dekker fence (`DMB ISH` on AArch64), and drains `u_flag` and all `R[0..N-1]` slots.

use crate::{
    se_lock::InitialSeLock,
    sync::{
        atomic::{dekker_fence, Ordering},
        kernel_env::{spin_wait_step, SpinWaitHook},
    },
};

impl<T, const N: usize> InitialSeLock<T, N> {
    /// Acquires exclusive (writer) access for `core`.
    ///
    /// Enqueues `core` in the FIFO CLH writer queue, sets `w_flag = true`, issues
    /// `dekker_fence()`, and waits for `u_flag` and all `readers[0..N]` slots to clear
    /// while invoking `hook` on every spin iteration.
    pub fn exclusive_acquire<H: SpinWaitHook>(&self, core: usize, hook: &mut H) {
        debug_assert!(core < N, "core index out of bounds");

        // 1. Serialize against competing writers in strict FIFO order.
        self.writer_queue.acquire(core, hook);

        // 2. Advertise writer presence and enforce store-load ordering before scanning.
        self.w_flag.store(true, Ordering::Release);
        dekker_fence();

        // 3. Wait for any active in-place upgrade to finish.
        while self.u_flag.load(Ordering::Acquire) {
            spin_wait_step(hook);
        }

        // 4. Drain all per-core reader slots.
        for peer in 0..N {
            while self.readers[peer].load(Ordering::Acquire) {
                spin_wait_step(hook);
            }
        }
    }

    /// Releases exclusive (writer) access for `core`.
    ///
    /// Clears `w_flag` with `Ordering::Release` so all critical-section writes are
    /// visible before handing off the CLH queue to the next waiting writer.
    #[inline(always)]
    pub fn exclusive_release(&self, core: usize) {
        debug_assert!(core < N, "core index out of bounds");
        debug_assert!(self.is_writer_active(), "w_flag must be active on exclusive_release");

        self.w_flag.store(false, Ordering::Release);
        self.writer_queue.release(core);
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;
    use crate::sync::kernel_env::NoOpSpinHook;
    use std::sync::{Arc, Barrier};
    use std::thread;

    #[test]
    fn exclusive_writers_drain_readers_and_serialize_updates() {
        const CORES: usize = 4;
        const WRITES_PER_CORE: u64 = 250;

        let lock = Arc::new(InitialSeLock::<u64, CORES>::new(0));
        let barrier = Arc::new(Barrier::new(CORES));

        // Verify writer waits until an active reader finishes.
        lock.shared_acquire(0);
        let lock_writer = Arc::clone(&lock);
        let writer_handle = thread::spawn(move || {
            let mut hook = NoOpSpinHook;
            lock_writer.exclusive_acquire(1, &mut hook);
            unsafe {
                lock_writer.write_unchecked(|v| *v += 100);
            }
            lock_writer.exclusive_release(1);
        });

        // Confirm reader still observes initial value before releasing.
        let observed = unsafe { lock.read_unchecked(0, |v| *v) };
        assert_eq!(observed, 0);
        lock.shared_release(0);
        writer_handle.join().unwrap();

        // Stress 4 concurrent exclusive writers incrementing the protected state.
        let mut handles = Vec::new();
        for core in 0..CORES {
            let lock_ref = Arc::clone(&lock);
            let barrier_ref = Arc::clone(&barrier);

            handles.push(thread::spawn(move || {
                let mut hook = NoOpSpinHook;
                barrier_ref.wait();

                for _ in 0..WRITES_PER_CORE {
                    lock_ref.exclusive_acquire(core, &mut hook);
                    unsafe {
                        lock_ref.write_unchecked(|v| *v += 1);
                    }
                    lock_ref.exclusive_release(core);
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        lock.shared_acquire(0);
        let final_val = unsafe { lock.read_unchecked(0, |v| *v) };
        lock.shared_release(0);
        assert_eq!(final_val, 100 + (CORES as u64) * WRITES_PER_CORE);
    }
}