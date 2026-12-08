//! Exhaustive weak-memory concurrency permutation tests using Loom.
//!
//! Run with:
//! `RUSTFLAGS="--cfg loom" cargo test --release --test loom_concurrency -- --nocapture`

#![cfg(loom)]

use loom::{sync::Arc, thread};
use rust_selock::{se_lock::InitialSeLock, sync::kernel_env::NoOpSpinHook};

/// Proves that `InitialSeLock` violates mutual exclusion between a reader and a writer:
/// `shared_acquire` sets `R[0] = true` without checking `w_flag` or issuing `dekker_fence()`,
/// allowing Core 0 to read `data` while Core 1 mutates `data` inside `exclusive_acquire`.
#[test]
#[should_panic]
fn loom_catches_reader_writer_mutual_exclusion_bug() {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(3);

    builder.check(|| {
        let lock = Arc::new(InitialSeLock::<u64, 2>::new(0));

        // Core 0: Shared reader
        let lock_reader = Arc::clone(&lock);
        let t_reader = thread::spawn(move || {
            lock_reader.shared_acquire(0);
            let _observed = unsafe { lock_reader.read_unchecked(0, |v| *v) };
            lock_reader.shared_release(0);
        });

        // Core 1: Exclusive writer
        let lock_writer = Arc::clone(&lock);
        let t_writer = thread::spawn(move || {
            let mut hook = NoOpSpinHook;
            lock_writer.exclusive_acquire(1, &mut hook);
            unsafe {
                lock_writer.write_unchecked(|v| *v += 1);
            }
            lock_writer.exclusive_release(1);
        });

        t_reader.join().unwrap();
        t_writer.join().unwrap();
    });
}

/// Proves that dropping `R[core]` when `try_upgrade` loses `u_flag` invalidates
/// state read during the preceding shared phase (requiring capability re-validation).
#[test]
#[should_panic]
fn loom_catches_stale_state_after_failed_upgrade() {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(3);

    builder.check(|| {
        // Represents a capability generation epoch initialized to 1.
        let lock = Arc::new(InitialSeLock::<u64, 2>::new(1));

        let mut handles = Vec::new();
        for core in 0..2 {
            let lock_ref = Arc::clone(&lock);
            handles.push(thread::spawn(move || {
                let mut hook = NoOpSpinHook;

                // Phase 1: Shared read of capability generation epoch.
                lock_ref.shared_acquire(core);
                let observed_epoch = unsafe { lock_ref.read_unchecked(core, |v| *v) };

                // Attempt in-place upgrade to mutate capability state.
                if lock_ref.try_upgrade(core, &mut hook) {
                    unsafe {
                        lock_ref.write_unchecked(|v| *v += 1);
                    }
                    lock_ref.upgrade_release(core);
                } else {
                    // Loser had `R[core]` dropped and must fall back to exclusive_acquire.
                    lock_ref.exclusive_acquire(core, &mut hook);
                    let current_epoch = unsafe { lock_ref.read_unchecked(core, |v| *v) };
                    lock_ref.exclusive_release(core);

                    // Fails when the upgrade winner already bumped the epoch from 1 to 2.
                    assert_eq!(
                        current_epoch, observed_epoch,
                        "stale capability epoch observed after failed in-place upgrade"
                    );
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }
    });
}
