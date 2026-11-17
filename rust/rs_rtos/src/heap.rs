//! The kernel heap: how many bytes are left, and how low the watermark got.
//!
//! `xPortGetFreeHeapSize()` answers "how many bytes can `pvPortMalloc()` still
//! hand out", `xPortGetMinimumEverFreeHeapSize()` the smallest value the first
//! one has returned since boot (`heap_4.c` / `heap_5.c` keep that counter).
//! Together they are what the probe prints as `mon ram`, which used to go
//! through two C shims in `rs_swindle/c_interface/bmp_interface_c.cpp`; the
//! numbers are read here instead so both languages ask the kernel directly.
//!
//! The prototypes live in FreeRTOS `portable.h`.  `c_interface/bindgen.py`
//! allowlists `xTask*` / `vTask*` / `vPort*` / ... only, so the two heap
//! queries are declared in this file rather than hand-editing the generated
//! `c_freertos.rs`.  Both kernels this crate is built against provide them:
//! esprit's `heap_4.c` (see `esprit/cmake/lnFreeRTOS.cmake`) and the ESP-IDF
//! port, which forwards them to the ESP heap.
//!
//! Only meaningful once the kernel heap exists, i.e. after `main()` has set up
//! `ucHeap` (`rust_esprit::bluepill_sys_init`).

unsafe extern "C" {
    /// `size_t xPortGetFreeHeapSize(void)` — FreeRTOS `portable.h`.
    fn xPortGetFreeHeapSize() -> usize;
    /// `size_t xPortGetMinimumEverFreeHeapSize(void)` — FreeRTOS `portable.h`.
    fn xPortGetMinimumEverFreeHeapSize() -> usize;
}

/// Bytes the kernel heap can still hand out.
pub fn free_bytes() -> usize {
    unsafe { xPortGetFreeHeapSize() }
}

/// Smallest [`free_bytes()`] since boot — the heap's low-water mark.
pub fn min_free_bytes() -> usize {
    unsafe { xPortGetMinimumEverFreeHeapSize() }
}

/// `(min_free_bytes(), free_bytes())`, the pair `mon ram` prints.
pub fn stats() -> (usize, usize) {
    (min_free_bytes(), free_bytes())
}
// EOF
