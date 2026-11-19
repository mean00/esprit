#![allow(dead_code)]
#[repr(C)]
pub struct ExtiRegisters {
    pub inten: u32,
    pub even: u32,
    pub rten: u32,
    pub ften: u32,
    pub swiev: u32,
    pub pd: u32,
}

const _: () = assert!(
    core::mem::offset_of!(ExtiRegisters, inten) == 0x00
        && core::mem::offset_of!(ExtiRegisters, pd) == 0x14
        && core::mem::size_of::<ExtiRegisters>() == 0x18
);

impl ExtiRegisters {
    #[inline(always)]
    pub fn ptr() -> *mut Self {
        rs_bluepill::EXTI_BASE as *mut Self
    }
}
