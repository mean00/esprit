//! Register map and field layout of the RP2040 GPIO blocks: SIO (the GPIO
//! function of the processor subsystem), IO_BANK0 (per-pin control) and
//! PADS_BANK0 (per-pin electricals).
//!
//! Numbers are the ones in `rp2040.md` (§2.3.1.7 for the SIO list, §2.19.2
//! Table 279 for the function select, §2.19.4/5 for IO_BANK0 and §2.19.6 for
//! PADS_BANK0). The RP2350 has the same layout for every field used here; its
//! pads add an ISO bit (bit 8) that a full-register write clears, which is what
//! esprit's C++ does too (`lnPads->PADS[pin] &= 0xff` before writing).
//!
//! The map is complete on purpose — a driver only uses part of it.
#![allow(dead_code)]

// --- Bases re-exported from rs_rp2xxx ---------------------------------

/// Single-cycle I/O block: the GPIO function of the CPU (same address on both chips).
pub use rs_rp2xxx::common::SIO_BASE;

/// Per-GPIO function select (`IO_BANK0_BASE`) and pad control
/// (`PADS_BANK0_BASE`, drive strength / pulls / input-output enable). They differ
/// between the chips (RP2040 `0x4001_4000` / `0x4001_c000`, RP2350 `0x4002_8000` /
/// `0x4003_8000`), so they come from `rs_rp2xxx`'s root re-export — the chip is
/// chosen in `rs_rp2xxx/src/lib.rs`, once, not here.
pub use rs_rp2xxx::{IO_BANK0_BASE, PADS_BANK0_BASE};

// --- SIO registers (SIO_BASE) ---------------------------------------------
// The SET/CLR/XOR registers are write-1-to-act and cannot be read back: they are
// the only ones this driver writes, so a read-modify-write race is impossible.

#[repr(C)]
pub struct SioRegisters {
    pub cpuid: u32,        // 0x000
    pub gpio_in: u32,      // 0x004
    pub gpio_hi_in: u32,   // 0x008
    _reserved_0c: u32,     // 0x00c
    pub gpio_out: u32,     // 0x010
    pub gpio_out_set: u32, // 0x014
    pub gpio_out_clr: u32, // 0x018
    pub gpio_out_xor: u32, // 0x01c
    pub gpio_oe: u32,      // 0x020
    pub gpio_oe_set: u32,  // 0x024
    pub gpio_oe_clr: u32,  // 0x028
    pub gpio_oe_xor: u32,  // 0x02c
}

const _: () = assert!(
    core::mem::offset_of!(SioRegisters, gpio_in) == 0x004
        && core::mem::offset_of!(SioRegisters, gpio_out) == 0x010
        && core::mem::offset_of!(SioRegisters, gpio_out_xor) == 0x01c
        && core::mem::offset_of!(SioRegisters, gpio_oe) == 0x020
        && core::mem::offset_of!(SioRegisters, gpio_oe_xor) == 0x02c,
    "SioRegisters layout mismatch (RP2040 §2.3.1.7)"
);

impl SioRegisters {
    #[inline(always)]
    pub const fn ptr() -> *mut Self {
        SIO_BASE as *mut Self
    }
}

// --- IO_BANK0 (per pin) ---------------------------------------------------

/// Every pin has an 8-byte block: STATUS then CTRL (datasheet §2.19.4).
#[repr(C)]
pub struct IoPinRegisters {
    pub status: u32, // 0x000
    pub ctrl: u32,   // 0x004
}

const _: () = assert!(
    core::mem::offset_of!(IoPinRegisters, ctrl) == 0x004
        && core::mem::size_of::<IoPinRegisters>() == 8,
    "IoPinRegisters: 8-byte block with CTRL at +0x004"
);

impl IoPinRegisters {
    #[inline(always)]
    pub const fn ptr(pin: u32) -> *mut Self {
        (IO_BANK0_BASE + pin * core::mem::size_of::<Self>() as u32) as *mut Self
    }
}

/// FUNCSEL field: the function this pin is driven by. `0x1f` is NULL.
pub const GPIO_CTRL_FUNCSEL_LSB: u32 = 0;
pub const GPIO_CTRL_FUNCSEL_MASK: u32 = 0x1f;
/// OEOVER field: who owns the output enable.
pub const GPIO_CTRL_OE_LSB: u32 = 12;
pub const GPIO_CTRL_OE_MASK: u32 = 0x3;

/// Output enable follows the peripheral (what a muxed pin wants).
pub const GPIO_CTRL_OE_NORMAL: u32 = 0;
/// Output enable is the inverse of the peripheral's.
pub const GPIO_CTRL_OE_INVERTED: u32 = 1;
/// Output enable forced off: the pad driver is high impedance.
pub const GPIO_CTRL_OE_DISABLE: u32 = 2;
/// Output enable forced on.
pub const GPIO_CTRL_OE_ENABLE: u32 = 3;

/// FUNCSEL value meaning "not muxed to anything".
pub const FUNCSEL_NULL: u32 = 0x1f;
/// SIO = function 5, on every pin (datasheet Table 279).
pub const FUNCSEL_SIO: u32 = 5;
/// SPI0 = F1, UART0 = F2, I2C0 = F3, PWM0 = F4: the F number names the
/// peripheral *instance*, so it is the same on every pin that can reach it.
/// (Same three esprit's C++ `lnPinMode` hardcodes, i.e. instance 0 only.)
pub const FUNCSEL_SPI0: u32 = 1;
pub const FUNCSEL_UART0: u32 = 2;
pub const FUNCSEL_PWM0: u32 = 4;
pub const FUNCSEL_PIO0: u32 = 6;
pub const FUNCSEL_PIO1: u32 = 7;

// --- PADS_BANK0 (per pin) -------------------------------------------------

/// VOLTAGE_SELECT is at 0x00, the pads follow one register each (datasheet §2.19.6).
#[repr(C)]
pub struct PadsBank0Registers {
    pub voltage_select: u32, // 0x00
    pub io: [u32; 30],       // 0x04..0x78
}

const _: () = assert!(
    core::mem::offset_of!(PadsBank0Registers, io) == 0x04,
    "PadsBank0Registers: io[0] at +0x04"
);

impl PadsBank0Registers {
    #[inline(always)]
    pub const fn ptr() -> *mut Self {
        PADS_BANK0_BASE as *mut Self
    }
}

/// Fast slew rate (`1` = fast, `0` = slow).
pub const PAD_SLEWFAST: u32 = 1 << 0;
/// Schmitt trigger enable (the pad reset state has it on).
pub const PAD_SCHMITT: u32 = 1 << 1;
/// Pull down enable.
pub const PAD_PDE: u32 = 1 << 2;
/// Pull up enable.
pub const PAD_PUE: u32 = 1 << 3;
/// Drive strength, two bits.
pub const PAD_DRIVE_LSB: u32 = 4;
pub const PAD_DRIVE_2MA: u32 = 0;
pub const PAD_DRIVE_4MA: u32 = 1;
pub const PAD_DRIVE_8MA: u32 = 2;
pub const PAD_DRIVE_12MA: u32 = 3;
/// Input enable: the pad's value reaches the input synchroniser.
pub const PAD_IE: u32 = 1 << 6;
/// Output disable: has priority over every output enable, so the pad floats.
pub const PAD_OD: u32 = 1 << 7;
