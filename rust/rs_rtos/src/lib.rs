#![no_std]
#![allow(non_upper_case_globals)]
#![allow(non_camel_case_types)]
#![allow(non_snake_case)]
#![allow(clashing_extern_declarations)]
#![allow(unsafe_op_in_unsafe_fn)]
#![allow(unused_imports)]

#[cfg(not(feature = "external_std"))]
extern crate alloc;

pub mod prelude {
    pub use core::cell::UnsafeCell;
    pub use core::convert::Infallible;
    pub use core::marker::PhantomData;
    pub use core::mem;
    pub use core::ops::{Deref, DerefMut};
    pub use core::ptr;
    pub use core::slice;
    pub use core::str;
    pub use core::time::Duration;

    #[cfg(not(feature = "external_std"))]
    pub use alloc::boxed::Box;
    #[cfg(not(feature = "external_std"))]
    pub use alloc::string::String;
    #[cfg(not(feature = "external_std"))]
    pub use alloc::vec::Vec;
    #[cfg(not(feature = "external_std"))]
    pub use core::alloc::{GlobalAlloc, Layout};
    #[cfg(not(feature = "external_std"))]
    pub use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};

    #[cfg(feature = "external_std")]
    pub use std::alloc::{GlobalAlloc, Layout};
    #[cfg(feature = "external_std")]
    pub use std::boxed::Box;
    #[cfg(feature = "external_std")]
    pub use std::string::String;
    #[cfg(feature = "external_std")]
    pub use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
    #[cfg(feature = "external_std")]
    pub use std::vec::Vec;
}

#[cfg(any(feature = "esp32", feature = "external_std", not(target_os = "none")))]
pub mod c_fast_event;
pub mod c_freertos;

/// Numbers that describe the kernel we link, one file per kernel.
mod kernel;

pub mod critical;
pub mod event;
/// Kernel heap statistics (`xPortGetFreeHeapSize` and the low-water mark).
pub mod heap;
pub mod queue;
/// Low-overhead static singletons (`LateSingleton`, `ConstSingleton`).
pub mod singleton;
pub mod sync;
/// Static cells for driver state (task side, critical-section guarded).
pub mod sync_cell;
pub mod task;
pub mod timer;

pub use critical::{CriticalSection, scheduler_running, with_critical};
pub use event::EventGroup;
/// The two heap numbers, also reachable flat as `rs_rtos::free_bytes()`.
pub use heap::{free_bytes, min_free_bytes};
pub use queue::Queue;
pub use singleton::{ConstSingleton, LateSingleton};
pub use sync::{
    Arc, BinarySemaphore, CountingSemaphore, LazyLock, Mutex, MutexGuard, OnceLock, RecursiveMutex,
    RecursiveMutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard, SemaphoreGuard,
};
pub use task::{
    CTaskEntry, Duration, Instant, TaskEntry, TaskHandle, TaskStorage, current, delay_ms, delay_us,
    ms_to_ticks, sleep, sleep_ms, spawn, spawn_raw, tick_count, time_ms, time_us, time_us64,
    yield_now,
};
pub use timer::PeriodicTimer;
