//! GD32 / CH32 `FMC` hardware backend for [`crate::NvmCore`].
//!
//! All flash operations check `[eeprom_begin .. eeprom_begin + eeprom_size]`,
//! run with `FMC` unlocked only inside an RAII guard that re-locks `CTL_LK`
//! on drop, and read-back verify every erase and write.

use core::ptr::{addr_of_mut, read_volatile, write_volatile};
use rs_fmc_bluepill::{
    CTL_CH32_FASTERASE, CTL_LK, CTL_START, FmcRegisters, KEY1, KEY2, STAT_BUSY, fast_lock,
    fast_unlock,
};
use rs_rtos::Mutex;

use crate::{FlashBackend, LN_NVM_SECTOR_SIZE, NvmCore};

const CH32_FAST_PAGE_SIZE: u32 = 128;
const CH32_FAST_PAGES_PER_SECTOR: u32 = LN_NVM_SECTOR_SIZE / CH32_FAST_PAGE_SIZE;
const LN_VENDOR_WCH: u32 = 3;

const CTL_PG: u32 = 1 << 0;
const CTL_PER: u32 = 1 << 1;
const STAT_PG_ERR: u32 = 1 << 3;
const STAT_WP_ERR: u32 = 1 << 4;
const STAT_WP_ENDF: u32 = 1 << 5;
const STAT_CLEAR_ALL: u32 = STAT_PG_ERR | STAT_WP_ERR | STAT_WP_ENDF;

unsafe extern "C" {
    static eeprom_begin: u8;
    static eeprom_size: u8;
}

fn eeprom_base() -> u32 {
    (&raw const eeprom_begin) as u32
}

fn eeprom_total_size() -> u32 {
    (&raw const eeprom_size) as u32
}

fn in_eeprom_bounds(addr: u32, len: u32) -> bool {
    let base = eeprom_base();
    let Some(end) = base.checked_add(eeprom_total_size()) else {
        return false;
    };
    let Some(req_end) = addr.checked_add(len) else {
        return false;
    };
    addr >= base && req_end <= end
}

fn is_wch_vendor() -> bool {
    #[cfg(target_arch = "arm")]
    {
        rust_esprit::rs_gd32fx::cpuid::vendor() == LN_VENDOR_WCH
    }
    #[cfg(not(target_arch = "arm"))]
    {
        false
    }
}

fn fmc_wait_not_busy() {
    let fmc = FmcRegisters::ptr();
    while unsafe { (read_volatile(addr_of_mut!((*fmc).stat)) & STAT_BUSY) != 0 } {}
}

struct FmcSession {
    _cs: rs_rtos::CriticalSection,
    ch32_fast: bool,
}

impl FmcSession {
    fn enter(ch32_fast: bool) -> Self {
        let cs = rs_rtos::CriticalSection::enter();
        fmc_wait_not_busy();
        let fmc = FmcRegisters::ptr();
        if ch32_fast {
            fast_unlock();
        } else {
            unsafe {
                if (read_volatile(addr_of_mut!((*fmc).ctl)) & CTL_LK) != 0 {
                    write_volatile(addr_of_mut!((*fmc).key), KEY1);
                    write_volatile(addr_of_mut!((*fmc).key), KEY2);
                }
            }
        }
        unsafe {
            write_volatile(addr_of_mut!((*fmc).stat), STAT_CLEAR_ALL);
        }
        Self { _cs: cs, ch32_fast }
    }
}

impl Drop for FmcSession {
    fn drop(&mut self) {
        let fmc = FmcRegisters::ptr();
        unsafe {
            let ctl = addr_of_mut!((*fmc).ctl);
            write_volatile(
                ctl,
                read_volatile(ctl) & !(CTL_PG | CTL_PER | CTL_CH32_FASTERASE | CTL_START),
            );
        }
        if self.ch32_fast {
            fast_lock();
        } else {
            unsafe {
                let ctl = addr_of_mut!((*fmc).ctl);
                write_volatile(ctl, read_volatile(ctl) | CTL_LK);
            }
        }
    }
}

fn fmc_check_writing() -> bool {
    let fmc = FmcRegisters::ptr();
    unsafe {
        let stat = read_volatile(addr_of_mut!((*fmc).stat));
        let ctl = addr_of_mut!((*fmc).ctl);
        write_volatile(ctl, read_volatile(ctl) & !CTL_PG);
        if (stat & (STAT_PG_ERR | STAT_WP_ERR)) != 0 {
            write_volatile(addr_of_mut!((*fmc).stat), STAT_PG_ERR | STAT_WP_ERR);
            return false;
        }
        write_volatile(addr_of_mut!((*fmc).stat), STAT_WP_ENDF);
        (stat & STAT_WP_ENDF) != 0
    }
}

fn verify_erased_range(addr: u32, len: u32) -> bool {
    if !in_eeprom_bounds(addr, len) {
        return false;
    }
    let mut i = 0u32;
    while i + 4 <= len && ((addr + i) & 3) == 0 {
        let w = unsafe { read_volatile((addr + i) as *const u32) };
        if w != 0xFFFF_FFFF {
            return false;
        }
        i += 4;
    }
    while i < len {
        let b = unsafe { read_volatile((addr + i) as *const u8) };
        if b != 0xFF {
            return false;
        }
        i += 1;
    }
    true
}

fn verify_written_bytes(addr: u32, expected: &[u8]) -> bool {
    for (i, &exp) in expected.iter().enumerate() {
        let actual = unsafe { read_volatile((addr + i as u32) as *const u8) };
        if actual != exp {
            return false;
        }
    }
    true
}

fn fmc_erase_sector_addr(addr: u32) -> bool {
    if (addr & (LN_NVM_SECTOR_SIZE - 1)) != 0 || !in_eeprom_bounds(addr, LN_NVM_SECTOR_SIZE) {
        return false;
    }
    let ch32 = is_wch_vendor();
    {
        let _session = FmcSession::enter(ch32);
        let fmc = FmcRegisters::ptr();
        if ch32 {
            let mut page_addr = addr;
            for _ in 0..CH32_FAST_PAGES_PER_SECTOR {
                unsafe {
                    let ctl = addr_of_mut!((*fmc).ctl);
                    write_volatile(ctl, read_volatile(ctl) | CTL_CH32_FASTERASE);
                    write_volatile(addr_of_mut!((*fmc).addr), page_addr);
                    write_volatile(ctl, read_volatile(ctl) | CTL_START);
                    fmc_wait_not_busy();
                    write_volatile(addr_of_mut!((*fmc).stat), STAT_WP_ENDF);
                    write_volatile(ctl, read_volatile(ctl) & !(CTL_CH32_FASTERASE | CTL_START));
                }
                page_addr += CH32_FAST_PAGE_SIZE;
            }
        } else {
            unsafe {
                let ctl = addr_of_mut!((*fmc).ctl);
                write_volatile(ctl, read_volatile(ctl) | CTL_PER);
                write_volatile(addr_of_mut!((*fmc).addr), addr);
                write_volatile(ctl, read_volatile(ctl) | CTL_START);
                fmc_wait_not_busy();
                let stat = read_volatile(addr_of_mut!((*fmc).stat));
                write_volatile(addr_of_mut!((*fmc).stat), STAT_CLEAR_ALL);
                write_volatile(ctl, read_volatile(ctl) & !CTL_PER);
                if (stat & (STAT_PG_ERR | STAT_WP_ERR)) != 0 {
                    return false;
                }
            }
        }
    }
    verify_erased_range(addr, LN_NVM_SECTOR_SIZE)
}

fn fmc_program_halfword(fmc: *mut FmcRegisters, dst: *mut u16, word: u16) -> bool {
    unsafe {
        let ctl = addr_of_mut!((*fmc).ctl);
        write_volatile(ctl, read_volatile(ctl) | CTL_PG);
        core::arch::asm!("nop");
        core::arch::asm!("nop");
        write_volatile(dst, word);
    }
    fmc_wait_not_busy();
    fmc_check_writing()
}

fn fmc_write_bytes(addr: u32, data: &[u8]) -> bool {
    if data.is_empty() {
        return true;
    }
    if !in_eeprom_bounds(addr, data.len() as u32) {
        return false;
    }
    let orig_addr = addr;
    let orig_data = data;
    let mut cur_addr = addr;
    let mut rem_data = data;

    {
        let _session = FmcSession::enter(false);
        let fmc = FmcRegisters::ptr();

        if (cur_addr & 1) != 0 {
            let prev = (cur_addr - 1) as *mut u16;
            let low = unsafe { read_volatile((cur_addr - 1) as *const u8) } as u16;
            let word = ((rem_data[0] as u16) << 8) | low;
            if !fmc_program_halfword(fmc, prev, word) {
                return false;
            }
            cur_addr += 1;
            rem_data = &rem_data[1..];
        }

        let mut ptr16 = cur_addr as *mut u16;
        let mut chunks = rem_data.chunks_exact(2);
        for pair in &mut chunks {
            let word = (pair[0] as u16) | ((pair[1] as u16) << 8);
            if !fmc_program_halfword(fmc, ptr16, word) {
                return false;
            }
            ptr16 = unsafe { ptr16.add(1) };
        }

        if let Some(&last) = chunks.remainder().first() {
            let high = unsafe { read_volatile((ptr16 as *const u8).add(1)) } as u16;
            let word = (last as u16) | (high << 8);
            if !fmc_program_halfword(fmc, ptr16, word) {
                return false;
            }
        }
    }

    verify_written_bytes(orig_addr, orig_data)
}

pub struct FmcFlash;

impl FlashBackend for FmcFlash {
    fn nb_sectors(&self) -> u32 {
        eeprom_total_size() / LN_NVM_SECTOR_SIZE
    }

    fn read(&self, sector: u32, offset: u32, out: &mut [u8]) -> bool {
        let addr = eeprom_base() + sector * LN_NVM_SECTOR_SIZE + offset;
        if !in_eeprom_bounds(addr, out.len() as u32) {
            return false;
        }
        let src = addr as *const u8;
        for (i, dst) in out.iter_mut().enumerate() {
            *dst = unsafe { read_volatile(src.add(i)) };
        }
        true
    }

    fn write(&mut self, sector: u32, offset: u32, data: &[u8]) -> bool {
        let addr = eeprom_base() + sector * LN_NVM_SECTOR_SIZE + offset;
        fmc_write_bytes(addr, data)
    }

    fn erase_sector(&mut self, sector: u32) -> bool {
        let addr = eeprom_base() + sector * LN_NVM_SECTOR_SIZE;
        fmc_erase_sector_addr(addr)
    }

    fn is_erased(&self, sector: u32, from_offset: u32, len: u32) -> bool {
        let addr = eeprom_base() + sector * LN_NVM_SECTOR_SIZE + from_offset;
        verify_erased_range(addr, len)
    }
}

static NVM: Mutex<NvmCore<FmcFlash>> = Mutex::new(NvmCore::new(FmcFlash));

pub struct Nvm;

impl Nvm {
    pub fn init() -> bool {
        NVM.lock().init_or_format()
    }

    pub fn format() -> bool {
        NVM.lock().format()
    }

    pub fn read(id: u16, out: &mut [u8]) -> bool {
        NVM.lock().read(id, out)
    }

    pub fn write(id: u16, data: &[u8]) -> bool {
        NVM.lock().write(id, data)
    }
}
