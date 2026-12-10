#![allow(unused_variables, unused_imports, unused_parens)]
#![allow(non_camel_case_types, non_snake_case, dead_code)]
#![feature(min_adt_const_params)]
#![no_std]

pub mod delay_timer;
pub mod dma_timer;
pub mod registers;
pub mod timer;

pub use delay_timer::{DelayTimer, DelayTimerCallback, delay_timer_interrupt_handler};
pub use dma_timer::{DmaTimer, DmaTimerError};
pub use timer::{ChannelMode, PwmTimer, Timer};

/// Vector entries for the delay-timer drivers (see `irq.rs`).
pub mod irq;
pub mod shim;
pub use shim::*;
