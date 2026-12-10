//! Hardware Microsecond Delay Timer (`DelayTimer`) with interrupt callback.
//!
//! Follows Esprit Rust Rule 1 (No Magic Numbers), Rule 2 (Platform Specific bluepill),
//! and Rule 6 (Idiomatic Rust & C++ Parity).
//!
//! Replicates `lnDelayTimer` from `esprit/mcus/common_bluepill/lnDelayTimer.cpp`.

use crate::registers::*;
use crate::timer::Timer;
use core::ffi::c_void;
use core::ptr::{null_mut, read_volatile, write_volatile};
use core::sync::atomic::{AtomicPtr, Ordering};
use rs_mcu_traits::Result as HalResult;
use rs_mcu_traits::handler::HandlerTable;
use rs_mcu_traits::timer;
use rs_rcu_bluepill::{Peripheral, get_clock};

/// C-style timer interrupt handler callback function pointer.
pub type DelayTimerCallback = Option<unsafe extern "C" fn(cookie: *mut c_void)>;

/// One handler slot per timer channel (the same channels `rs_timer_bluepill` uses).
static DELAY_HANDLERS: HandlerTable<dyn timer::DelayHandler, TIMER_MAX_INSTANCES> =
    HandlerTable::new();

unsafe extern "C" {
    #[link_name = "\u{1}_Z17lnEnableInterruptRK5LnIRQ"]
    fn ln_enable_interrupt(irq: *const u32);

    #[link_name = "\u{1}_Z18lnDisableInterruptRK5LnIRQ"]
    fn ln_disable_interrupt(irq: *const u32);
}

// Lock-free ISR-safe dispatch table for raw C callbacks (matching `rs_dma_bluepill`).
// Using `AtomicPtr` avoids calling `critical_section::with` (`vPortEnterCritical`) inside
// `TIMERx_IRQHandler`, which triggers FreeRTOS `configASSERT` on Cortex-M4.
static RAW_HANDLERS: [AtomicPtr<()>; TIMER_MAX_INSTANCES] =
    [const { AtomicPtr::new(null_mut()) }; TIMER_MAX_INSTANCES];
static RAW_COOKIES: [AtomicPtr<c_void>; TIMER_MAX_INSTANCES] =
    [const { AtomicPtr::new(null_mut()) }; TIMER_MAX_INSTANCES];

/// Hardware microsecond delay alarm timer with update interrupt callback.
pub struct DelayTimer {
    timer: Timer,
    timer_idx: u32,
    irq_num: u32,
    handler: DelayTimerCallback,
    cookie: *mut c_void,
}

impl DelayTimer {
    /// Create a new DelayTimer instance on a hardware timer (1..=4).
    ///
    /// Timer indices 1 to 4 correspond to hardware TIM2..TIM5 (or TIMER1..TIMER4 in Esprit).
    pub fn new(timer_idx: u32) -> Result<Self, &'static str> {
        if timer_idx == 0 || timer_idx >= (TIMER_MAX_INSTANCES as u32) {
            return Err("Invalid delay timer index: must be 1..=4");
        }

        let timer = Timer::new(timer_idx)?;
        let irq_num = LN_IRQ_TIMER1 + timer_idx - 1;

        Ok(Self {
            timer,
            timer_idx,
            irq_num,
            handler: None,
            cookie: core::ptr::null_mut(),
        })
    }

    /// Create a new DelayTimer instance with channel parameter (C++ API parity).
    pub fn new_with_channel(timer_idx: u32, _channel: u32) -> Result<Self, &'static str> {
        Self::new(timer_idx)
    }

    /// Return the timer index (1..=4).
    #[inline]
    pub fn timer_idx(&self) -> u32 {
        self.timer_idx
    }

    /// Register interrupt callback and cookie.
    pub fn set_interrupt(&mut self, handler: DelayTimerCallback, cookie: *mut c_void) {
        self.handler = handler;
        self.cookie = cookie;
        let idx = self.timer_idx as usize;
        if idx < TIMER_MAX_INSTANCES {
            let fn_ptr = handler.map_or(null_mut(), |f| f as *mut ());
            RAW_COOKIES[idx].store(cookie, Ordering::Release);
            RAW_HANDLERS[idx].store(fn_ptr, Ordering::Release);
        }
    }

    /// Enable the hardware timer update interrupt in NVIC/PFIC and DIEN.
    pub fn enable_interrupt(&mut self) {
        unsafe {
            ln_enable_interrupt(&self.irq_num);
            let regs = TimerRegisters::ptr(self.timer_idx);
            let dien_ptr = core::ptr::addr_of_mut!((*regs).dien);
            let mut dien = read_volatile(dien_ptr);
            dien |= TIMER_DMAINTEN_UPIE;
            write_volatile(dien_ptr, dien);
        }
    }

    /// Disable the hardware timer update interrupt in DIEN and NVIC/PFIC.
    pub fn disable_interrupt(&mut self) {
        unsafe {
            let regs = TimerRegisters::ptr(self.timer_idx);
            let dien_ptr = core::ptr::addr_of_mut!((*regs).dien);
            let mut dien = read_volatile(dien_ptr);
            dien &= !TIMER_DMAINTEN_UPIE;
            write_volatile(dien_ptr, dien);
            ln_disable_interrupt(&self.irq_num);
        }
    }

    /// Arm the timer to expire after `duration_us` microseconds and trigger the interrupt.
    pub fn arm(&mut self, duration_us: u32) {
        self.disable_interrupt();
        self.timer.disable();

        let periph = match self.timer_idx {
            TIMER_INSTANCE_0 => Peripheral::Timer0,
            TIMER_INSTANCE_1 => Peripheral::Timer1,
            TIMER_INSTANCE_2 => Peripheral::Timer2,
            TIMER_INSTANCE_3 => Peripheral::Timer3,
            TIMER_INSTANCE_4 => Peripheral::Timer4,
            _ => Peripheral::Timer1,
        };

        let clock = (get_clock(periph) / HZ_PER_MHZ).max(1); // clock cycles per µs
        let us = duration_us.max(1);
        let (psc, car) = if let Some(cycles) = us.checked_mul(clock) {
            let psc = ((cycles - 1) >> TIMER_PRESCALER_SHIFT).min(TIMER_PRESCALER_MASK);
            let div = psc + 1;
            let car = ((cycles + div / 2) / div)
                .saturating_sub(1)
                .clamp(1, TIMER_PRESCALER_MASK);
            (psc, car)
        } else {
            // Fallback for multi-minute delays (> 44.7 s at 96 MHz): 1 ms prescaled ticks.
            let psc = (clock * 1_000).saturating_sub(1).min(TIMER_PRESCALER_MASK);
            let car = (us / 1_000)
                .saturating_sub(1)
                .clamp(1, TIMER_PRESCALER_MASK);
            (psc, car)
        };

        let regs = TimerRegisters::ptr(self.timer_idx);
        unsafe {
            rs_mcu_traits::reg_write!(regs, ctl0, TIMER_CTL0_SPM | TIMER_CTL0_UPS);
            rs_mcu_traits::reg_write!(regs, ctl1, 0);
            rs_mcu_traits::reg_write!(regs, dien, 0);
            rs_mcu_traits::reg_write!(regs, psc, psc);
            rs_mcu_traits::reg_write!(regs, car, car);
            rs_mcu_traits::reg_write!(regs, cnt, 0);
            // Latch PSC and CAR into hardware shadow registers; UPS=1 prevents UPG from asserting UPIF.
            rs_mcu_traits::reg_write!(regs, swevg, TIMER_SWEVG_UPG);
            rs_mcu_traits::reg_write!(regs, intf, 0);
        }

        self.enable_interrupt();
        self.timer.enable();
    }

    /// Internal IRQ handler called when hardware update interrupt fires.
    pub fn on_irq(&mut self) {
        self.disable_interrupt();
        self.timer.disable();

        let regs = TimerRegisters::ptr(self.timer_idx);
        unsafe {
            let intf_ptr = core::ptr::addr_of_mut!((*regs).intf);
            let mut intf = read_volatile(intf_ptr);
            intf &= !TIMER_INTF_UPIF;
            write_volatile(intf_ptr, intf);
        }

        if let Some(handler) = self.handler {
            unsafe {
                handler(self.cookie);
            }
        }
    }
}

impl timer::DelayTimer for DelayTimer {
    /// Arm the one-shot delay, in microseconds (the timer runs at 1 MHz).
    fn arm_us(&mut self, duration_us: u32) -> HalResult<()> {
        DelayTimer::arm(self, duration_us);
        Ok(())
    }

    /// Typed handler dispatched directly by `delay_timer_interrupt_handler`.
    fn set_handler(&mut self, handler: Option<&'static dyn timer::DelayHandler>) {
        DELAY_HANDLERS.set(self.timer_idx as usize, handler);
        self.set_interrupt(None, null_mut());
    }

    fn enable_interrupt(&mut self) {
        DelayTimer::enable_interrupt(self);
    }

    fn disable_interrupt(&mut self) {
        DelayTimer::disable_interrupt(self);
    }
}

impl Drop for DelayTimer {
    fn drop(&mut self) {
        self.timer.disable();
        self.disable_interrupt();
        let idx = self.timer_idx as usize;
        if idx < TIMER_MAX_INSTANCES {
            RAW_HANDLERS[idx].store(null_mut(), Ordering::Release);
            RAW_COOKIES[idx].store(null_mut(), Ordering::Release);
        }
        DELAY_HANDLERS.set(idx, None);
    }
}

/// Central interrupt dispatcher invoked by vector ISR handlers.
pub fn delay_timer_interrupt_handler(timer_id: usize) {
    if timer_id >= TIMER_MAX_INSTANCES {
        return;
    }

    let regs = TimerRegisters::ptr(timer_id as u32);
    unsafe {
        let intf_ptr = core::ptr::addr_of_mut!((*regs).intf);
        let mut intf = read_volatile(intf_ptr);
        intf &= !TIMER_INTF_UPIF;
        write_volatile(intf_ptr, intf);

        let dien_ptr = core::ptr::addr_of_mut!((*regs).dien);
        let mut dien = read_volatile(dien_ptr);
        dien &= !TIMER_DMAINTEN_UPIE;
        write_volatile(dien_ptr, dien);

        let ctl0_ptr = core::ptr::addr_of_mut!((*regs).ctl0);
        let mut ctl0 = read_volatile(ctl0_ptr);
        ctl0 &= !TIMER_CTL0_CEN;
        write_volatile(ctl0_ptr, ctl0);
    }

    let fn_ptr = RAW_HANDLERS[timer_id].load(Ordering::Acquire);
    if !fn_ptr.is_null() {
        let cookie = RAW_COOKIES[timer_id].load(Ordering::Acquire);
        let handler: unsafe extern "C" fn(*mut c_void) = unsafe { core::mem::transmute(fn_ptr) };
        unsafe { handler(cookie) };
    }

    if let Some(handler) = unsafe { DELAY_HANDLERS.isr_get(timer_id) } {
        handler.on_elapsed();
    }

    if let Some(handler) = unsafe { crate::timer::TIMER_HANDLERS.isr_get(timer_id) } {
        handler.on_tick();
    }
}
