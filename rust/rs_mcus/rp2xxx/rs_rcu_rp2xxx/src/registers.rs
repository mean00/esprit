//! RCU offsets, clock indices and defaults that are **the same on the RP2040 and
//! the RP2350**.
//!
//! `RESETS` / `CLOCKS` / `SYSINFO` sit at different addresses on the two chips, so
//! the bases come from `rs_rp2xxx`'s root re-export. The reset-bit tables, the
//! USB/ADC clock indices and the `get_reset_bit` mapping differ, so they live in
//! `registers_rp2040.rs` / `registers_rp2350.rs`, selected by `registers.rs`.
//!
//! Numbers are RP2040 datasheet §2.14 / §2.15 / §2.20 and RP2350 §7.5 / §7.6.

#![allow(dead_code)]

// --- Bases (selected per chip by rs_rp2xxx) ------------------------------------

/// Subsystem resets block.
pub use rs_rp2xxx::RESETS_BASE;
/// Clock generators / dividers block.
pub use rs_rp2xxx::CLOCKS_BASE;

// --- Atomic register aliases (the RP2xxx standard set) -------------------------

pub const ATOMIC_NORMAL_OFFSET: u32 = 0x0000;
pub const ATOMIC_XOR_OFFSET: u32 = 0x1000;
pub const ATOMIC_SET_OFFSET: u32 = 0x2000;
pub const ATOMIC_CLR_OFFSET: u32 = 0x3000;

// --- RESETS register block ----------------------------------------------------

#[repr(C)]
pub struct ResetsRegisters {
    pub reset: u32,      // 0x00
    pub wdsel: u32,      // 0x04
    pub reset_done: u32, // 0x08
}

const _: () = assert!(
    core::mem::offset_of!(ResetsRegisters, wdsel) == 0x04
        && core::mem::offset_of!(ResetsRegisters, reset_done) == 0x08
        && core::mem::size_of::<ResetsRegisters>() == 0x0c,
    "ResetsRegisters layout mismatch (RP2040 §2.14.3)"
);

impl ResetsRegisters {
    #[inline(always)]
    pub const fn ptr() -> *mut Self {
        RESETS_BASE as *mut Self
    }

    #[inline(always)]
    pub const fn set_ptr() -> *mut Self {
        (RESETS_BASE + ATOMIC_SET_OFFSET) as *mut Self
    }

    #[inline(always)]
    pub const fn clr_ptr() -> *mut Self {
        (RESETS_BASE + ATOMIC_CLR_OFFSET) as *mut Self
    }
}

// --- CLOCKS register block and fields -----------------------------------------

#[repr(C)]
pub struct ClocksRegisters {
    _reserved_00: [u32; 15], // 0x00..0x38
    pub clk_sys_ctrl: u32,   // 0x3c
    _reserved_40: [u32; 2],  // 0x40..0x44
    pub clk_peri_ctrl: u32,  // 0x48
    _reserved_4c: [u32; 21], // 0x4c..0x9c
    pub wake_en0: u32,       // 0xa0
    pub wake_en1: u32,       // 0xa4
    pub sleep_en0: u32,      // 0xa8
    pub sleep_en1: u32,      // 0xac
}

const _: () = assert!(
    core::mem::offset_of!(ClocksRegisters, clk_sys_ctrl) == 0x3c
        && core::mem::offset_of!(ClocksRegisters, clk_peri_ctrl) == 0x48
        && core::mem::offset_of!(ClocksRegisters, wake_en0) == 0xa0
        && core::mem::offset_of!(ClocksRegisters, sleep_en1) == 0xac,
    "ClocksRegisters layout mismatch (RP2040 §2.15.7)"
);

impl ClocksRegisters {
    #[inline(always)]
    pub const fn ptr() -> *mut Self {
        CLOCKS_BASE as *mut Self
    }
}

pub const CLOCKS_CLK_PERI_CTRL_ENABLE_LSB: u32 = 11;
pub const CLOCKS_CLK_PERI_CTRL_ENABLE_MASK: u32 = 1 << CLOCKS_CLK_PERI_CTRL_ENABLE_LSB;

// --- SYSINFO ------------------------------------------------------------------

pub const SYSINFO_CHIP_ID_OFFSET: u32 = 0x00;
pub const SYSINFO_CHIP_ID_PART_LSB: u32 = 12;
pub const SYSINFO_CHIP_ID_PART_MASK: u32 = 0xffff;
pub const SYSINFO_CHIP_ID_PART_RP2040: u32 = 0x0002;

// --- Clock indices for `clock_get_hz` (identical up to `clk_peri`) ------------
//
// The chip files add the USB / ADC indices: the RP2350 inserted `clk_hstx` at 7.

pub const CLK_GPOUT0_INDEX: u32 = 0;
pub const CLK_GPOUT1_INDEX: u32 = 1;
pub const CLK_GPOUT2_INDEX: u32 = 2;
pub const CLK_GPOUT3_INDEX: u32 = 3;
pub const CLK_REF_INDEX: u32 = 4;
pub const CLK_SYS_INDEX: u32 = 5;
pub const CLK_PERI_INDEX: u32 = 6;

// --- Fallbacks, used only when `clock_get_hz` reports 0 ------------------------

pub const DEFAULT_SYS_CLOCK_HZ: u32 = 125_000_000;
pub const DEFAULT_PERI_CLOCK_HZ: u32 = 125_000_000;
pub const DEFAULT_USB_CLOCK_HZ: u32 = 48_000_000;
pub const DEFAULT_ADC_CLOCK_HZ: u32 = 48_000_000;
pub const DEFAULT_TIMER_CLOCK_HZ: u32 = 1_000_000;
