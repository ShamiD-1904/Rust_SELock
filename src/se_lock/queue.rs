//! First-In, First-Out (FIFO) Craig, Landin and Hagersten (CLH) queue lock.
//!
//! Serializes exclusive writers in strict FIFO order while ensuring each waiting
//! core spins on a distinct 64-byte cache line and polls Inter-Processor Interrupts (IPIs).

use crate::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    cache::CachePadded,
    kernel_env::{spin_wait_step, SpinWaitHook},
};

/// Single queue node aligned to its own 64-byte Level 1 (L1) cache line.
pub struct ClhNode {
    locked: AtomicBool,
}

impl ClhNode {
    fn new(locked: bool) -> Self {
        Self {
            locked: AtomicBool::new(locked),
        }
    }
}

/// Cache-isolated FIFO CLH queue lock parameterized over `N` cores.
pub struct ClhQueueLock<const N: usize> {
    /// Tail index pointing to the last enqueued node (`N` denotes the initial dummy node).
    tail: CachePadded<AtomicUsize>,
    /// Initial unlocked sentinel node (`index == N`).
    dummy: CachePadded<ClhNode>,
    /// Pool of `N` per-core queue nodes (`indices 0..N`).
    nodes: [CachePadded<ClhNode>; N],
    /// Index of the unqueued node currently owned by each core.
    my_node: [CachePadded<AtomicUsize>; N],
    /// Index of the predecessor node each core is waiting on or will reclaim on release.
    pred_node: [CachePadded<AtomicUsize>; N],
}

impl<const N: usize> ClhQueueLock<N> {
    /// Creates a new unlocked CLH queue lock for `N` cores.
    pub fn new() -> Self {
        assert!(N > 0, "ClhQueueLock requires at least 1 core");
        Self {
            tail: CachePadded::new(AtomicUsize::new(N)),
            dummy: CachePadded::new(ClhNode::new(false)),
            nodes: core::array::from_fn(|_| CachePadded::new(ClhNode::new(false))),
            my_node: core::array::from_fn(|c| CachePadded::new(AtomicUsize::new(c))),
            pred_node: core::array::from_fn(|_| CachePadded::new(AtomicUsize::new(N))),
        }
    }

    #[inline(always)]
    fn node(&self, idx: usize) -> &ClhNode {
        if idx == N {
            &self.dummy
        } else {
            &self.nodes[idx]
        }
    }

    /// Enqueues `core` at the tail and spins locally on its predecessor's cache line
    /// until granted exclusive ownership, polling `hook` on every wait iteration.
    pub fn acquire<H: SpinWaitHook>(&self, core: usize, hook: &mut H) {
        debug_assert!(core < N, "core index out of bounds");

        let my_idx = self.my_node[core].load(Ordering::Relaxed);
        self.node(my_idx).locked.store(true, Ordering::Relaxed);

        // Atomically splice our node onto the tail and retrieve our predecessor.
        let pred_idx = self.tail.swap(my_idx, Ordering::AcqRel);
        self.pred_node[core].store(pred_idx, Ordering::Relaxed);

        // Spin locally on predecessor's cache line while servicing IPIs.
        while self.node(pred_idx).locked.load(Ordering::Acquire) {
            spin_wait_step(hook);
        }
    }

    /// Releases ownership to the successor in the queue and recycles the predecessor's node.
    pub fn release(&self, core: usize) {
        debug_assert!(core < N, "core index out of bounds");

        let my_idx = self.my_node[core].load(Ordering::Relaxed);
        let pred_idx = self.pred_node[core].load(Ordering::Relaxed);

        // Publish completion of all critical-section writes to our successor.
        self.node(my_idx).locked.store(false, Ordering::Release);

        // Reclaim the predecessor's now-unused node for our next acquisition.
        self.my_node[core].store(pred_idx, Ordering::Relaxed);
    }
}

impl<const N: usize> Default for ClhQueueLock<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;
    use crate::sync::kernel_env::NoOpSpinHook;
    use std::sync::{Arc, Barrier};
    use std::thread;

    #[test]
    fn clh_enforces_mutual_exclusion_across_cores() {
        const CORES: usize = 4;
        const ITERS: usize = 500;

        let lock = Arc::new(ClhQueueLock::<CORES>::new());
        let shared_counter = Arc::new(AtomicUsize::new(0));
        let start_barrier = Arc::new(Barrier::new(CORES));

        let mut handles = Vec::new();
        for core in 0..CORES {
            let lock_ref = Arc::clone(&lock);
            let counter_ref = Arc::clone(&shared_counter);
            let barrier_ref = Arc::clone(&start_barrier);

            handles.push(thread::spawn(move || {
                let mut hook = NoOpSpinHook;
                barrier_ref.wait();

                for _ in 0..ITERS {
                    lock_ref.acquire(core, &mut hook);
                    let prev = counter_ref.load(Ordering::Relaxed);
                    counter_ref.store(prev + 1, Ordering::Relaxed);
                    lock_ref.release(core);
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        assert_eq!(shared_counter.load(Ordering::Acquire), CORES * ITERS);
    }
}