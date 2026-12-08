# Rust_SELock

`#![no_std]` prototype and empirical evaluation of a per-processor Shared-Exclusive (SE) lock for multicore **seL4** on Armv8 (Raspberry Pi 4B / Cortex-A72) and QEMU.

## Repository Structure

- `src/sync/atomic.rs` : Conditional `core::sync::atomic` / `loom::sync::atomic` primitives and `dekker_fence()` (`SeqCst` / `DMB ISH`).
- `src/sync/cache.rs` : 64-byte L1 cache-line alignment wrapper (`CachePadded<T>`).
- `src/sync/kernel_env.rs` : Zero-cost `SpinWaitHook` trait for polling Inter-Processor Interrupts (IPIs) during spin-waits.
- `src/se_lock/queue.rs` : Cache-isolated FIFO Craig, Landin and Hagersten (CLH) queue lock for exclusive writers.
- `src/se_lock/{mod,shared,upgrade,exclusive}.rs` : `InitialSeLock<T, N>` implementation modeling the initial three-mode protocol (`R[0..N-1]`, `W`, `U`).
- `tests/miri_checks.rs` : Miri Undefined Behavior (UB), Stacked Borrows, and 40-core alignment audit.
- `tests/loom_concurrency.rs` : Loom weak-memory counterexample proofs for broken reader-writer exclusion and stale upgrade state.
- `examples/scaling_sim.rs` : 1-to-64 core L1D footprint, $O(1)$ read / $O(N)$ writer scan latency, and contention benchmark.
- `docs/initial_design_flaws.md` : Full analysis of Loom traces, scaling metrics, and architectural fixes for the successor repository.

## Verification & Benchmark Commands

```bash
# 1. Build #![no_std] library and run standard unit/integration tests
cargo check && cargo test

# 2. Run Miri memory-safety and alignment audit
cargo +nightly miri test

# 3. Run Loom weak-memory permutation counterexamples
RUSTFLAGS="--cfg loom" cargo test --release --test loom_concurrency -- --nocapture

# 4. Run 1-to-64 core scaling and contention benchmark
cargo run --release --example scaling_sim
