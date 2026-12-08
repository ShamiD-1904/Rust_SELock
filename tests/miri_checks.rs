//! Miri Undefined Behavior (UB), pointer-aliasing, and 64-byte alignment audit
//! for `InitialSeLock`.

#![cfg(not(loom))]

use rust_selock::{
    se_lock::InitialSeLock,
    sync::{cache::L1_CACHE_LINE_SIZE, kernel_env::NoOpSpinHook},
};

#[test]
fn miri_verifies_40_core_alignment_and_non_overlapping_slots() {
    let lock = InitialSeLock::<[u64; 4], 40>::new([1, 2, 3, 4]);

    assert_eq!(
        core::mem::align_of::<InitialSeLock<[u64; 4], 40>>(),
        L1_CACHE_LINE_SIZE
    );

    // Touch every reader slot across all 40 cores to verify bounds and alignment under Miri.
    for core in 0..40 {
        lock.shared_acquire(core);
        assert!(lock.is_reader_active(core));
        let sum = unsafe { lock.read_unchecked(core, |arr| arr.iter().sum::<u64>()) };
        assert_eq!(sum, 10);
        lock.shared_release(core);
        assert!(!lock.is_reader_active(core));
    }
}

#[test]
fn miri_verifies_aliasing_across_shared_upgrade_and_exclusive_cycles() {
    let lock = InitialSeLock::<u64, 4>::new(0);
    let mut hook = NoOpSpinHook;

    // 1. Shared read -> in-place upgrade -> mutable write -> upgrade release
    lock.shared_acquire(0);
    let v0 = unsafe { lock.read_unchecked(0, |v| *v) };
    assert_eq!(v0, 0);

    assert!(lock.try_upgrade(0, &mut hook));
    unsafe {
        lock.write_unchecked(|v| *v += 25);
    }
    lock.upgrade_release(0);

    // 2. Exclusive acquire -> mutable write -> exclusive release
    lock.exclusive_acquire(1, &mut hook);
    unsafe {
        lock.write_unchecked(|v| *v *= 2);
    }
    lock.exclusive_release(1);

    // 3. Final shared verification
    lock.shared_acquire(2);
    let final_val = unsafe { lock.read_unchecked(2, |v| *v) };
    lock.shared_release(2);
    assert_eq!(final_val, 50);
}
