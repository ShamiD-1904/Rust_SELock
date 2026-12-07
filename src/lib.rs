//! Per-Processor Shared-Exclusive (SE) Lock for Multicore seL4 Performance Isolation.
//!
//! Designed as a `#![no_std]` library so the synchronization primitives mirror bare-metal
//! kernel constraints while remaining verifiable in userspace via Loom, Miri, and Verus.

#![cfg_attr(not(test), no_std)]

pub mod baseline;
pub mod model;
pub mod se_lock;
pub mod sync;

#[cfg(test)]
mod tests {
    #[test]
    fn crate_scaffolding_compiles() {
        assert_eq!(2 + 2, 4);
    }
}
