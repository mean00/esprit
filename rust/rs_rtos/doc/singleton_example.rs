//! Reference example for `LateSingleton<T>` and `ConstSingleton<T>`.
//!
//! NOTE: This file is documentation only and is intentionally NOT compiled
//! into `rs_rtos`. See `latesingleton.md` for full rationale and guidelines.

use rs_rtos::{ConstSingleton, EventGroup, LateSingleton};

// ---------------------------------------------------------------------------
// 1. Hardware driver singleton (initialized at runtime in strict boot order)
// ---------------------------------------------------------------------------

struct LcdDriver {
    width: usize,
    height: usize,
}

impl LcdDriver {
    fn new(width: usize, height: usize) -> Self {
        Self { width, height }
    }

    fn fill(&mut self, _color: u16) {}
    fn text(&mut self, _x: usize, _y: usize, _s: &str) {}
}

static LCD: LateSingleton<LcdDriver> = LateSingleton::empty();

pub fn init_lcd() {
    LCD.init(LcdDriver::new(320, 240));
}

pub fn with_lcd<R>(f: impl FnOnce(&mut LcdDriver) -> R) -> R {
    LCD.with(f)
}

// ---------------------------------------------------------------------------
// 2. Compile-time-initialized state singleton (zero overhead, no `init()`)
// ---------------------------------------------------------------------------

struct ScreenHistory {
    prev_y: [u8; 240],
}

impl ScreenHistory {
    const fn new() -> Self {
        Self { prev_y: [0; 240] }
    }
}

static HISTORY: ConstSingleton<ScreenHistory> = ConstSingleton::new(ScreenHistory::new());

// ---------------------------------------------------------------------------
// 3. Composing operations without nested borrows or discarded wrapper structs
// ---------------------------------------------------------------------------

fn clear_on(lcd: &mut LcdDriver) {
    lcd.fill(0x0000);
}

fn banner_on(lcd: &mut LcdDriver, title: &str) {
    lcd.text(8, 8, title);
}

/// Single-call public API for callers.
pub fn clear_screen() {
    with_lcd(clear_on);
}

/// Multi-step redraw: acquires `LCD` once and composes `*_on` helpers.
pub fn redraw_page(title: &str) {
    HISTORY.with(|h| h.prev_y.fill(120));
    with_lcd(|lcd| {
        clear_on(lcd);
        banner_on(lcd, title);
    });
}

// ---------------------------------------------------------------------------
// 4. Static FreeRTOS EventGroup (zero heap, shared `&self` access via `get()`)
// ---------------------------------------------------------------------------

static MAIN_EVENTS: LateSingleton<EventGroup> = LateSingleton::empty();

pub fn app_main() {
    init_lcd();

    let mut evt = EventGroup::uninit();
    evt.init_static();
    evt.take_ownership();
    MAIN_EVENTS.init(evt);

    redraw_page("Ready");
    let _bits = MAIN_EVENTS.get().wait_events(0xFF, 100);
}
