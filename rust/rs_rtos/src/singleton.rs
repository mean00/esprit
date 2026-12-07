//! Low-overhead static singletons for embedded (`no_std`) firmware.
//!
//! # Rationale
//!
//! Embedded firmware frequently holds board-level hardware singletons (display
//! controller, ADC driver, PWM timer, port arbiter, UI state) that:
//!
//! - must be initialized in an **explicit boot order** (unlike `LazyLock`, which
//!   initializes on first arbitrary access),
//! - require **mutable (`&mut T`)** access without leaking `&'static mut T`
//!   references that can alias and cause Undefined Behavior,
//! - live in `.bss` with **zero heap allocation** and **zero FreeRTOS control
//!   block overhead** (each `rs_rtos::Mutex` / `OnceLock` embeds an 80-byte
//!   `StaticQueue_t`), and
//! - cannot run inside an interrupt-masking critical section like
//!   [`crate::sync_cell::SyncCell::with`] because operations may perform slow
//!   bus I/O or block on RTOS primitives.
//!
//! # Provided Types
//!
//! - [`LateSingleton<T>`]: starts empty (`const fn empty()`), initialized once
//!   at runtime via [`LateSingleton::init`]. Uses `Option<T>`, so niche types
//!   like `Box<T>` or `NonNull<T>` incur **0 bytes** of tag overhead.
//! - [`ConstSingleton<T>`]: initialized at compile time (`const fn new(value)`),
//!   incurs **0 bytes** of overhead in release builds (`sizeof(T)`).
//!
//! # Concurrency Contract
//!
//! Neither type acquires a mutex or masks interrupts. They are sound when:
//!
//! 1. All accesses happen from a **single task** (e.g. the UI/main loop task),
//!    **or**
//! 2. Callers hold an **external lock** (e.g. a `BinarySemaphore`) around every
//!    `with(...)` call, **or**
//! 3. `init()` completes during single-threaded startup before other tasks
//!    start.
//!
//! In debug builds (`cfg(debug_assertions)`), an `AtomicBool` guard detects
//! accidental re-entrant or concurrent borrows and panics immediately. In
//! release builds, `with(...)` compiles down to a direct static access.
//!
//! # When to Use Something Else
//!
//! - **Multi-task concurrent mutable access**: use `rs_rtos::Mutex<T>` (or
//!   `rust_esprit::std::sync::Mutex<T>`).
//! - **Short, non-blocking ISR/task state**: use `rs_rtos::sync_cell::SyncCell<T>`
//!   or `core::sync::atomic::Atomic*`.
//! - **Static FreeRTOS primitives**: use `EventGroup::uninit()` + `init_static()`,
//!   `BinarySemaphore::new_static(...)`, and `TaskStorage<N>`.
//!
//! See `latesingleton.md` and `doc/singleton_example.rs` for full usage patterns.

use core::cell::UnsafeCell;
#[cfg(debug_assertions)]
use core::sync::atomic::{AtomicBool, Ordering};

#[cfg(debug_assertions)]
#[inline(always)]
fn try_acquire_borrow(flag: &AtomicBool) -> bool {
    #[cfg(target_has_atomic = "8")]
    {
        !flag.swap(true, Ordering::Acquire)
    }
    #[cfg(not(target_has_atomic = "8"))]
    {
        critical_section::with(|_| {
            let was = flag.load(Ordering::Acquire);
            if !was {
                flag.store(true, Ordering::Release);
            }
            !was
        })
    }
}

/// Runtime-initialized static singleton with scoped `&mut T` access.
///
/// Use for drivers or objects that cannot be constructed in a `const fn` and
/// must be initialized in a specific startup sequence.
pub struct LateSingleton<T> {
    inner: UnsafeCell<Option<T>>,
    #[cfg(debug_assertions)]
    borrowed: AtomicBool,
}

// SAFETY: Access is serialized by the caller's single-task or external-lock
// invariant, and references are strictly scoped to the closure passed to
// `with` / `try_with` (never leaked as `&'static mut`).
unsafe impl<T> Sync for LateSingleton<T> {}

impl<T> LateSingleton<T> {
    /// Creates an uninitialized singleton.
    pub const fn empty() -> Self {
        Self {
            inner: UnsafeCell::new(None),
            #[cfg(debug_assertions)]
            borrowed: AtomicBool::new(false),
        }
    }

    /// Initializes the singleton once.
    ///
    /// Panics in debug builds if called more than once.
    pub fn init(&self, value: T) {
        self.with_slot(|slot| {
            debug_assert!(slot.is_none(), "LateSingleton::init called more than once");
            *slot = Some(value);
        });
    }

    /// Returns `true` if [`init`](Self::init) has been called.
    #[inline(always)]
    pub fn is_initialized(&self) -> bool {
        self.with_slot(|slot| slot.is_some())
    }

    /// Runs `f` with an exclusive `&mut T` to the initialized value.
    ///
    /// Panics if [`init`](Self::init) has not been called yet.
    #[inline(always)]
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        self.try_with(f)
            .expect("LateSingleton::with called before init()")
    }

    /// Runs `f` with an exclusive `&mut T` if initialized, or returns `None`.
    #[inline(always)]
    pub fn try_with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        self.with_slot(|slot| slot.as_mut().map(f))
    }

    /// Returns a shared `&T` to the initialized value (for `Sync` types such
    /// as `EventGroup` that are initialized once and only accessed via `&self`).
    ///
    /// Panics if [`init`](Self::init) has not been called yet.
    #[inline(always)]
    pub fn get(&self) -> &T
    where
        T: Sync,
    {
        self.try_get()
            .expect("LateSingleton::get called before init()")
    }

    /// Returns a shared `&T` if initialized, or `None`.
    #[inline(always)]
    pub fn try_get(&self) -> Option<&T>
    where
        T: Sync,
    {
        #[cfg(debug_assertions)]
        debug_assert!(
            !self.borrowed.load(Ordering::Acquire),
            "LateSingleton::get while exclusively borrowed via with()"
        );
        // SAFETY: `T: Sync`, initialized once before shared access, and not
        // mutably borrowed via `with()`.
        unsafe { (*self.inner.get()).as_ref() }
    }

    #[inline(always)]
    fn with_slot<R>(&self, f: impl FnOnce(&mut Option<T>) -> R) -> R {
        #[cfg(debug_assertions)]
        assert!(
            try_acquire_borrow(&self.borrowed),
            "re-entrant or concurrent borrow of LateSingleton"
        );
        // SAFETY: Scoped borrow; caller guarantees single-task or externally
        // synchronized access.
        let result = f(unsafe { &mut *self.inner.get() });
        #[cfg(debug_assertions)]
        self.borrowed.store(false, Ordering::Release);
        result
    }
}

/// Compile-time-initialized static singleton with scoped `&mut T` access.
///
/// Use for state structs or buffers that have a `const fn new()` constructor.
/// In release builds, this has zero size and runtime overhead over a raw
/// `static mut`, without exposing `unsafe` or `&'static mut` aliasing.
pub struct ConstSingleton<T> {
    inner: UnsafeCell<T>,
    #[cfg(debug_assertions)]
    borrowed: AtomicBool,
}

// SAFETY: Access is serialized by the caller's single-task or external-lock
// invariant, and references are strictly scoped to the closure passed to `with`.
unsafe impl<T> Sync for ConstSingleton<T> {}

impl<T> ConstSingleton<T> {
    /// Creates an initialized singleton with `value`.
    pub const fn new(value: T) -> Self {
        Self {
            inner: UnsafeCell::new(value),
            #[cfg(debug_assertions)]
            borrowed: AtomicBool::new(false),
        }
    }

    /// Runs `f` with an exclusive `&mut T` to the contained value.
    #[inline(always)]
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        #[cfg(debug_assertions)]
        assert!(
            try_acquire_borrow(&self.borrowed),
            "re-entrant or concurrent borrow of ConstSingleton"
        );
        // SAFETY: Scoped borrow; caller guarantees single-task or externally
        // synchronized access.
        let result = f(unsafe { &mut *self.inner.get() });
        #[cfg(debug_assertions)]
        self.borrowed.store(false, Ordering::Release);
        result
    }
}
