//! High-level DmaTimer coordinating Timer and DMA peripherals.
//!
//! Exposes a clean, high-level API for PWM generation with DMA circular buffering.
//! Neither this module nor consumers need to know how hardware registers are accessed.

use crate::registers::*;
use crate::timer::{ChannelMode, Timer};
use rs_dma_bluepill::{DmaChannel, DmaEngine};
use rs_gpio_bluepill::Pin;
use rs_pinout48_bluepill::{PinTimerConfig, setup_timer_pin, setup_timer_pin_hardware};

/// Error type for DmaTimer initialization.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum DmaTimerError {
    PinNotSupported,
    InvalidClock,
    InvalidChannel,
}

/// High-level Timer + DMA controller for high-throughput PWM streams (e.g., WS2812B).
pub struct DmaTimer {
    timer: Timer,
    channel: u32,
    pin: Pin,
    dma: DmaChannel,
    rollover: u32,
}

impl DmaTimer {
    /// Create a new `DmaTimer` for the given GPIO pin with compile-time constant resolution.
    ///
    /// The pin mapping is evaluated at compile-time, allowing the compiler to dead-code
    /// eliminate peripheral tables when PIN is constant.
    #[inline]
    pub fn for_pin<const PIN: Pin>() -> Result<Self, DmaTimerError> {
        let (timer_idx, channel, dma_engine, dma_channel_idx, needs_remap) =
            PinTimerConfig::<PIN>::MAPPING.ok_or(DmaTimerError::PinNotSupported)?;

        setup_timer_pin_hardware(PIN, needs_remap);

        let timer = Timer::new(timer_idx).map_err(|_| DmaTimerError::InvalidChannel)?;
        let dma = DmaChannel::new(dma_engine, dma_channel_idx);

        Ok(Self {
            timer,
            channel,
            pin: PIN,
            dma,
            rollover: 0,
        })
    }

    /// Create a new `DmaTimer` for the given GPIO pin.
    ///
    /// Automatically resolves the pin to its corresponding Timer peripheral,
    /// Channel, DMA engine, and DMA channel using `rs_pinout48_bluepill`.
    #[inline]
    pub fn new(pin: Pin) -> Result<Self, DmaTimerError> {
        let (timer_idx, channel, dma_engine, dma_channel_idx) =
            setup_timer_pin(pin).ok_or(DmaTimerError::PinNotSupported)?;

        let timer = Timer::new(timer_idx).map_err(|_| DmaTimerError::InvalidChannel)?;
        let dma = DmaChannel::new(dma_engine, dma_channel_idx);

        Ok(Self {
            timer,
            channel,
            pin,
            dma,
            rollover: 0,
        })
    }

    /// Return the auto-reload rollover count (ARR + 1) for the current PWM frequency.
    #[inline]
    pub fn rollover(&self) -> u32 {
        self.rollover
    }

    /// Configure the pin and timer for PWM output at `frequency_hz`.
    ///
    /// Returns the timer rollover period on success.
    #[inline]
    pub fn pwm_setup(&mut self, frequency_hz: u32) -> Result<u32, DmaTimerError> {
        // Configure timer via its high-level API
        self.timer.disable();
        let rollover = self
            .timer
            .set_frequency(frequency_hz)
            .map_err(|_| DmaTimerError::InvalidClock)?;

        self.timer.set_channel_mode(self.channel, ChannelMode::Pwm0);
        self.timer
            .set_channel_compare(self.channel, rollover / PWM_HALF_DUTY_DIVISOR);
        self.timer.set_channel_output(self.channel, true);

        self.rollover = rollover;
        Ok(rollover)
    }

    /// Start a circular DMA transfer from the memory buffer to the timer compare register.
    #[inline]
    pub fn start_dma(&mut self, data: *const u8, length: usize) {
        let periph_addr = self.timer.channel_compare_reg_addr(self.channel);
        let mem_addr = data as usize as u32;

        // Configure DMA in circular mode (8-bit source, 16-bit destination)
        self.dma
            .begin_circular_tx_transfer(periph_addr, mem_addr, length as u32, false, true);

        // Preload compare register with rollover / 2 and restore PWM mode
        self.timer
            .set_channel_compare(self.channel, self.rollover / PWM_HALF_DUTY_DIVISOR);
        self.timer.enable_channel_dma(self.channel, true);
        self.timer.set_dma_on_compare_event(true);
        self.timer.set_channel_mode(self.channel, ChannelMode::Pwm0);

        // Disable timer, preload CNT = CAR - 1 to trigger immediate rollover into byte 0
        self.timer.disable();
        let car = self.timer.auto_reload();
        self.timer.set_counter(car.saturating_sub(1));
        self.timer.set_channel_output(self.channel, true);
        self.timer.enable();
    }

    /// Attach an ISR callback invoked on DMA half-transfer (is_half = true) and transfer-complete (is_half = false).
    pub fn attach_dma_callback(
        &mut self,
        cb: unsafe extern "C" fn(bool, *mut core::ffi::c_void),
        cookie: *mut core::ffi::c_void,
    ) {
        self.dma.attach_callback(cb, cookie);
    }

    /// Detach the DMA ISR callback and disable DMA interrupts.
    pub fn detach_dma_callback(&mut self) {
        self.dma.detach_callback();
    }

    /// Check if DMA half-transfer event occurred.
    #[inline]
    pub fn is_half_transfer(&self) -> bool {
        self.dma.is_half_transfer()
    }

    /// Clear DMA half-transfer event flag.
    #[inline]
    pub fn clear_half_transfer(&mut self) {
        self.dma.clear_half_transfer();
    }

    /// Check if DMA transfer-complete event occurred.
    #[inline]
    pub fn is_transfer_complete(&self) -> bool {
        self.dma.is_transfer_complete()
    }

    /// Clear DMA transfer-complete event flag.
    #[inline]
    pub fn clear_transfer_complete(&mut self) {
        self.dma.clear_transfer_complete();
    }

    /// Return the number of remaining transfers in DMA CNDTR.
    #[inline]
    pub fn remaining_dma_transfers(&self) -> u32 {
        self.dma.remaining_transfers()
    }

    /// Stop Timer and DMA, forcing the output channel low.
    #[inline]
    pub fn stop(&mut self) {
        self.timer.disable();
        self.timer.set_channel_output(self.channel, false);
        self.timer.enable_channel_dma(self.channel, false);
        self.timer.set_channel_compare(self.channel, 0);
        self.timer
            .set_channel_mode(self.channel, ChannelMode::ForceLow);
        self.dma.end_transfer();
    }
}
