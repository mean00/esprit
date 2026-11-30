# `LateSingleton<T>` & `ConstSingleton<T>`

Low-overhead, zero-heap static singletons for `no_std` Esprit firmware (and host simulators via `rust_esprit`).

## Why Not `LazyLock` / `OnceLock` / `lazy_static` / `Mutex`?

| Primitive | Extra RAM (`.bss`) | Access | Notes |
|---|---|---|---|
| `ConstSingleton<T>` | **0 B** (release) | `&mut T` (scoped) | Compile-time init (`const fn new()`). |
| `LateSingleton<T>` | **0 B** (niche `Box<T>`) / **1 B** | `&mut T` (scoped) | Explicit `init()` preserves hardware boot order. |
| `rs_rtos::SyncCell<T>` | **0 B** | `&mut T` (IRQ masked) | Short non-blocking critical sections only. |
| `rs_rtos::Mutex<T>` | **80 B** (`StaticQueue_t`) | `&mut T` (blocking) | Use when multiple tasks share mutable state. |
| `rs_rtos::OnceLock<T>` / `LazyLock<T>` | **80 B** (`StaticQueue_t`) | `&T` only | Needs `Mutex<T>` for `&mut` (160 B total); lazy init hides boot order. |
| `EventGroup::uninit()` + `init_static()` | **0 heap** | `&self` | Built-in static pattern for FreeRTOS event groups. |
| `Atomic*` | **0 B** | Lock-free | Best for ISR-shared scalar flags and counters. |

## Rules of Use

1. **Single-task or externally locked**: `LateSingleton` and `ConstSingleton` do not lock a mutex or disable interrupts. Only use them when:
   - all accesses happen on one task (e.g. the UI / main loop task), **or**
   - an external lock (e.g. a `BinarySemaphore`) guards every `with(...)` call.
2. **Never nest `with(...)` on the same singleton**:
   - In debug builds, re-entering `with(...)` on the same singleton panics immediately.
   - To compose operations, write internal helpers taking `&mut T` and call them from a single outer `with(|x| { ... })` block.
3. **Never cache `&'static mut T` across singletons**:
   - If `Display` draws using `TFT`, `Display` should own only its own state (`ConstSingleton<DisplayState>`) and call `with_tft(|tft| ...)` when drawing — never store `&'static mut Ili9341` inside `Display`.

## Quick Usage

### 1. Runtime-Initialized Driver (`LateSingleton<T>`)

```rust
use rust_esprit::LateSingleton;

static DRIVER: LateSingleton<MyDriver> = LateSingleton::empty();

pub fn init_driver(pin: u32) {
    DRIVER.init(MyDriver::new(pin));
}

pub fn with_driver<R>(f: impl FnOnce(&mut MyDriver) -> R) -> R {
    DRIVER.with(f)
}
```

### 2. Compile-Time-Initialized State (`ConstSingleton<T>`)

```rust
use rust_esprit::ConstSingleton;

struct DisplayState {
    prev_pos: [u8; 256],
}

impl DisplayState {
    const fn new() -> Self {
        Self { prev_pos: [0; 256] }
    }
}

static STATE: ConstSingleton<DisplayState> = ConstSingleton::new(DisplayState::new());

pub fn reset_history() {
    STATE.with(|s| s.prev_pos.fill(120));
}
```

### 3. Composing Without Nesting

```rust
fn clear_on(drv: &mut MyDriver, color: u16) {
    drv.fill(color);
}

fn draw_title_on(drv: &mut MyDriver, title: &str) {
    drv.text(0, 0, title);
}

// One borrow, multiple operations — zero temporary wrapper structs:
pub fn new_page(title: &str) {
    with_driver(|drv| {
        clear_on(drv, 0x0000);
        draw_title_on(drv, title);
    });
}
```

See `doc/singleton_example.rs` for a complete multi-module example (not compiled into `rs_rtos`).
