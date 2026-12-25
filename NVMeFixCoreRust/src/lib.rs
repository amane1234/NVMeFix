//! The parts of NVMeFix that compute on data from the SSD and its PCIe link, in Rust, with the C ABI of
//! NVMeFix/nvmefix_core.h:
//!   - apst.rs:   the APST table and the operational power states from the Identify Controller data
//!   - hmb.rs:    the Host Memory Buffer the SSD asks for and its descriptors
//!   - quirks.rs: the quirk tables (PCI IDs, boards, model and firmware strings)
//!   - l1ss.rs:   ASPM L1.2 timing and the register sequence of pcie_l1ss.hpp
//!
//! `no_std`, no allocation, no globals; the object needs nothing from the kernel except memset/memcpy.
//! `panic=abort` with a trapping panic handler. tests/check_core.py compares it with the C++ it replaced.

// `fuzzing` is set by cargo-fuzz (fuzz/): the crate then links into a std binary and uses its panic handler
#![cfg_attr(not(any(test, fuzzing)), no_std)]
#![allow(clippy::missing_safety_doc)]

pub mod apst;
pub mod hmb;
pub mod l1ss;
pub mod quirks;

use core::ffi::c_void;

#[cfg(not(any(test, fuzzing)))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // Nothing here should panic. Should one slip in, trap (a kernel panic with a fault address) instead of hanging.
    #[cfg(target_arch = "x86_64")]
    unsafe {
        core::arch::asm!("ud2", options(noreturn))
    }
    #[cfg(not(target_arch = "x86_64"))]
    loop {}
}

unsafe fn bytes<'a>(p: *const u8, len: usize) -> &'a [u8] {
    if p.is_null() || len == 0 {
        &[]
    } else {
        core::slice::from_raw_parts(p, len)
    }
}

/// The bytes of a NUL-terminated string in a buffer of size bytes, None for NULL
unsafe fn c_str<'a>(p: *const u8, size: usize) -> Option<&'a [u8]> {
    if p.is_null() {
        return None;
    }
    let b = bytes(p, size);
    Some(match b.iter().position(|&c| c == 0) {
        Some(n) => &b[..n],
        None => b,
    })
}

#[no_mangle]
pub unsafe extern "C" fn nvmefix_apst_table(
    id_ctrl: *const u8,
    size: usize,
    no_deepest_ps: bool,
    latency_limit_us: u64,
    policy: *const apst::Policy,
    out: *mut apst::Apst,
) -> bool {
    let Some(out) = out.as_mut() else { return false };
    let table = policy.as_ref().and_then(|p| apst::table(bytes(id_ctrl, size), no_deepest_ps, latency_limit_us, p));
    match table {
        Some(t) => {
            *out = t;
            true
        }
        None => {
            *out = apst::Apst::default();
            false
        }
    }
}

/// The number of operational states written to states (32 entries), -1 for invalid identify data
#[no_mangle]
pub unsafe extern "C" fn nvmefix_operational_states(id_ctrl: *const u8, size: usize, states: *mut u8) -> i32 {
    let Some(states) = (states as *mut [u8; apst::MAX_STATES]).as_mut() else { return -1 };
    match apst::operational(bytes(id_ctrl, size), states) {
        Some(n) => n as i32,
        None => -1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn nvmefix_hmb_plan_for(id_ctrl: *const u8, size: usize, max_bytes: u64, out: *mut hmb::Plan) -> bool {
    let Some(out) = out.as_mut() else { return false };
    let plan = hmb::plan(bytes(id_ctrl, size), max_bytes);
    *out = plan.unwrap_or_default();
    plan.is_some()
}

#[no_mangle]
pub unsafe extern "C" fn nvmefix_hmb_describe(addr: u64, size: u64, out: *mut hmb::Desc) -> bool {
    let Some(out) = out.as_mut() else { return false };
    let desc = hmb::desc(addr, size);
    *out = desc.unwrap_or_default();
    desc.is_some()
}

#[no_mangle]
pub extern "C" fn nvmefix_pci_quirks(vendor: u32, device: u32) -> u32 {
    quirks::pci(vendor, device)
}

#[no_mangle]
pub unsafe extern "C" fn nvmefix_board_quirks(
    vendor: u32,
    device: u32,
    oem_vendor: *const u8,
    oem_product: *const u8,
    oem_board: *const u8,
    size: usize,
) -> u32 {
    quirks::board(vendor, device, c_str(oem_vendor, size), c_str(oem_product, size), c_str(oem_board, size))
}

#[no_mangle]
pub unsafe extern "C" fn nvmefix_core_quirks(vid: u16, mn: *const u8, mn_size: usize, fr: *const u8, fr_size: usize) -> u32 {
    quirks::core(vid, bytes(mn, mn_size), bytes(fr, fr_size))
}

/// nvmefix_l1ss_port in nvmefix_core.h
#[repr(C)]
pub struct CPort {
    pub ctx: *mut c_void,
    pub pcie: u16,
    pub l1ss: u16,
    pub read16: Option<unsafe extern "C" fn(*mut c_void, u16) -> u16>,
    pub read32: Option<unsafe extern "C" fn(*mut c_void, u16) -> u32>,
    pub write16: Option<unsafe extern "C" fn(*mut c_void, u16, u16)>,
    pub write32: Option<unsafe extern "C" fn(*mut c_void, u16, u32)>,
}

impl l1ss::Port for CPort {
    fn pcie(&self) -> u16 {
        self.pcie
    }
    fn l1ss(&self) -> u16 {
        self.l1ss
    }
    fn read16(&mut self, off: u16) -> u16 {
        // checked non-NULL by nvmefix_l1ss_enable()
        unsafe { self.read16.map_or(u16::MAX, |f| f(self.ctx, off)) }
    }
    fn read32(&mut self, off: u16) -> u32 {
        unsafe { self.read32.map_or(u32::MAX, |f| f(self.ctx, off)) }
    }
    fn write16(&mut self, off: u16, v: u16) {
        if let Some(f) = self.write16 {
            unsafe { f(self.ctx, off, v) }
        }
    }
    fn write32(&mut self, off: u16, v: u32) {
        if let Some(f) = self.write32 {
            unsafe { f(self.ctx, off, v) }
        }
    }
}

/// L1SS::enableASPML12(); returns an L1SS::Result
#[no_mangle]
pub unsafe extern "C" fn nvmefix_l1ss_enable(parent: *mut CPort, child: *mut CPort, timing: *mut l1ss::Timing) -> u32 {
    let (Some(parent), Some(child), Some(timing)) = (parent.as_mut(), child.as_mut(), timing.as_mut()) else {
        return l1ss::UNSUPPORTED;
    };
    *timing = l1ss::Timing::default();
    for p in [&*parent, &*child] {
        if p.read16.is_none() || p.read32.is_none() || p.write16.is_none() || p.write32.is_none() {
            return l1ss::UNSUPPORTED;
        }
    }
    l1ss::enable(parent, child, timing)
}
