/// The C entries of the clock/reset driver (`drop_C.md` P6).
///
/// `esprit/mcus/common_bluepill/lnRCU.cpp` is not compiled in a Rust build: this crate
/// owns the per-family APB/AHB tables. `esprit/include/lnRCU.h` turns the static
/// `lnPeripherals::` members into inline forwarders to these when `LN_RUST_BLUEPILL` is
/// defined, so the family C++ (`lnRCU_armgd32.cpp`, `lnRCU_systemClock_*`,
/// `lnUSBD*.cpp`, `lnRunTime_*`, the inline `lnTimerWatch`) is unchanged.
///
/// [`Peripheral`] carries the C++ `enum Peripherals` values verbatim (`pNONE = 0` ..
/// `pUSBFS_OTG_CH32v3x`, then the clock-only `pAPB1 = 100` .. `pSYSCLOCK`), which is why
/// the conversion is a range check plus a cast.

use crate::{disable, enable, reset, Peripheral};

/// `enum Peripherals` spans 0..=37 and then 100..=102 (`esprit/include/lnPeripherals.h`).
fn peripheral_of(value: i32) -> Option<Peripheral> {
    match value {
        0 => Some(Peripheral::None),
        1 => Some(Peripheral::Spi0),
        2 => Some(Peripheral::Spi1),
        3 => Some(Peripheral::Spi2),
        4 => Some(Peripheral::Uart0),
        5 => Some(Peripheral::Uart1),
        6 => Some(Peripheral::Uart2),
        7 => Some(Peripheral::Uart3),
        8 => Some(Peripheral::Uart4),
        9 => Some(Peripheral::I2c0),
        10 => Some(Peripheral::I2c1),
        11 => Some(Peripheral::Can0),
        12 => Some(Peripheral::Can1),
        13 => Some(Peripheral::Dac),
        14 => Some(Peripheral::Pmu),
        15 => Some(Peripheral::Bkp),
        16 => Some(Peripheral::Wwdgt),
        17 => Some(Peripheral::Timer0),
        18 => Some(Peripheral::Timer1),
        19 => Some(Peripheral::Timer2),
        20 => Some(Peripheral::Timer3),
        21 => Some(Peripheral::Timer4),
        22 => Some(Peripheral::Timer5),
        23 => Some(Peripheral::Timer6),
        24 => Some(Peripheral::Usb),
        25 => Some(Peripheral::Adc0),
        26 => Some(Peripheral::Adc1),
        27 => Some(Peripheral::GpioA),
        28 => Some(Peripheral::GpioB),
        29 => Some(Peripheral::GpioC),
        30 => Some(Peripheral::GpioD),
        31 => Some(Peripheral::GpioE),
        32 => Some(Peripheral::Afio),
        33 => Some(Peripheral::Dma0),
        34 => Some(Peripheral::Dma1),
        35 => Some(Peripheral::Ethernet),
        36 => Some(Peripheral::UsbHsCh32v3x),
        37 => Some(Peripheral::UsbFsOtgCh32v3x),
        100 => Some(Peripheral::Apb1),
        101 => Some(Peripheral::Apb2),
        102 => Some(Peripheral::SysClock),
        _ => None,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn lnPeripherals_enable(periph: i32) {
    if let Some(p) = peripheral_of(periph) {
        enable(p);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn lnPeripherals_disable(periph: i32) {
    if let Some(p) = peripheral_of(periph) {
        disable(p);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn lnPeripherals_reset(periph: i32) {
    if let Some(p) = peripheral_of(periph) {
        reset(p);
    }
}

/// `LN_RCU *arcu = (LN_RCU *)LN_RCU_ADR;` - the register pointer every family file
/// dereferences (`arcu->CFG0`, ...). `lnRCU.cpp` held it; the family C++ only reads it,
/// so it lives here as a plain pointer variable in `.data`.
#[unsafe(no_mangle)]
pub static mut arcu: *mut u32 = rs_bluepill::RCU_BASE as *mut u32;
