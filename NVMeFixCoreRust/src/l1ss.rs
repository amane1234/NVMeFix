//! ASPM L1.2 on the SSD's PCIe link (pcie_l1ss.hpp, after Linux drivers/pci/pcie/aspm.c): the timing from both
//! ports' L1 PM Substates capabilities, and the register sequence that programs it, reads it back and restores
//! the previous configuration on a mismatch. The capabilities and every readback come from the devices.
//!
//! The same register accesses in the same order as L1SS::enableASPML12() for every configuration space
//! (Tests/l1ss_diff.cpp compares the two access by access).

// PCI Express capability
pub const PCIE_FLAGS: u16 = 0x02;
pub const LINK_CTL: u16 = 0x10;
pub const DEV_CAP2: u16 = 0x24;
pub const DEV_CTL2: u16 = 0x28;
const LINK_CTL_ASPM_MASK: u16 = 0x3;
const LINK_CTL_ASPM_L1: u16 = 0x2;
const DEV_CAP2_LTR: u32 = 1 << 11;
const DEV_CTL2_LTR: u16 = 1 << 10;

// L1 PM Substates extended capability
pub const CAP: u16 = 0x04;
pub const CTL1: u16 = 0x08;
pub const CTL2: u16 = 0x0C;
const CAP_ASPM_L12: u32 = 1 << 2;
const CAP_L1PMSS: u32 = 1 << 4;
const CTL1_PCIPM_L12: u32 = 1 << 0;
const CTL1_ASPM_L12: u32 = 1 << 2;
const CTL1_L12_MASK: u32 = CTL1_PCIPM_L12 | CTL1_ASPM_L12;
const CTL1_CM_RESTORE: u32 = 0x0000_FF00;
const CTL1_TH_VALUE: u32 = 0x03FF_0000;
const CTL1_TH_SCALE: u32 = 0xE000_0000;
const CTL1_THRESHOLD: u32 = CTL1_TH_VALUE | CTL1_TH_SCALE;
/// T_POWER_ON value 7:3, scale 1:0
const CTL2_MASK: u32 = 0xFB;

/// L1SS::Result
pub const ENABLED: u32 = 0;
pub const ALREADY_ENABLED: u32 = 1;
pub const UNSUPPORTED: u32 = 2;
pub const NO_LTR: u32 = 3;
pub const L1_OFF: u32 = 4;
pub const BAD_TIMING: u32 = 5;
pub const RESTORED: u32 = 6;
pub const LINK_LOST: u32 = 7;

/// L1SS::Timing (nvmefix_l1ss_timing in nvmefix_core.h)
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    pub ctl1: u32,
    pub ctl2: u32,
    pub threshold_us: u32,
    pub power_on_us: u32,
    pub common_mode_us: u32,
}

/// Port T_POWER_ON in microseconds; scale 3 is reserved
pub fn power_on_us(scale: u32, value: u32) -> u32 {
    match scale {
        0 => value * 2,
        1 => value * 10,
        2 => value * 100,
        _ => 0,
    }
}

/// LTR_L1.2_THRESHOLD: a 10-bit value times 1, 32, 1024, 32768, 1048576 or 33554432 ns, rounded up
pub fn encode_threshold(threshold_us: u32) -> (u32, u32) {
    let ns = threshold_us as u64 * 1000;
    let mut unit = 1u64;
    let mut scale = 0u32;
    while scale < 5 && ns > unit * 0x3FF {
        unit *= 32;
        scale += 1;
    }
    let value = ns.div_ceil(unit).min(0x3FF) as u32;
    (scale, value)
}

/// aspm_calc_l12_info(): the larger restore time and T_POWER_ON of both ports, and the L0-L1.2-L0 threshold.
/// None for a reserved T_POWER_ON scale.
pub fn timing(parent_cap: u32, child_cap: u32) -> Option<Timing> {
    let (ps, pv) = ((parent_cap >> 16) & 3, (parent_cap >> 19) & 0x1F);
    let (cs, cv) = ((child_cap >> 16) & 3, (child_cap >> 19) & 0x1F);
    if ps == 3 || cs == 3 {
        return None;
    }
    let mut t = Timing { common_mode_us: ((parent_cap >> 8) & 0xFF).max((child_cap >> 8) & 0xFF), ..Timing::default() };
    if power_on_us(ps, pv) > power_on_us(cs, cv) {
        t.ctl2 = ps | pv << 3;
        t.power_on_us = power_on_us(ps, pv);
    } else {
        t.ctl2 = cs | cv << 3;
        t.power_on_us = power_on_us(cs, cv);
    }
    // PCIe r3.1 sec 5.5.3.3.1: T(POWER_OFF) is at most 2 us and T(L1.2) at least 4 us
    t.threshold_us = 2 + 4 + t.common_mode_us + t.power_on_us;
    let (scale, value) = encode_threshold(t.threshold_us);
    t.ctl1 = t.common_mode_us << 8 | value << 16 | scale << 29;
    Some(t)
}

/// One end of the link: the offsets of its PCI Express and L1 PM Substates capabilities and its configuration
/// space. read16/write16 are only used below 0x100.
pub trait Port {
    fn pcie(&self) -> u16;
    fn l1ss(&self) -> u16;
    fn read16(&mut self, off: u16) -> u16;
    fn read32(&mut self, off: u16) -> u32;
    fn write16(&mut self, off: u16, v: u16);
    fn write32(&mut self, off: u16, v: u32);
}

#[derive(Clone, Copy, Default)]
struct Saved {
    link: u16,
    dev2: u16,
    ctl1: u32,
    ctl2: u32,
}

fn read_saved(p: &mut dyn Port) -> Saved {
    let (pcie, l1ss) = (p.pcie(), p.l1ss());
    let link = p.read16(pcie.wrapping_add(LINK_CTL));
    let dev2 = p.read16(pcie.wrapping_add(DEV_CTL2));
    let ctl1 = p.read32(l1ss.wrapping_add(CTL1));
    let ctl2 = p.read32(l1ss.wrapping_add(CTL2));
    Saved { link, dev2, ctl1, ctl2 }
}

/// L1SS::enableASPML12(): parent is the upstream end (root or switch downstream port), child the SSD.
///
/// Order (PCIe r6.0 sec 5.5.4, 7.5.3.7): LTR on from the root down; ASPM off downstream first, since the L1 PM
/// Substates enables may only change while ASPM L1 is disabled; L1.2 enables off while the timing is
/// programmed; T_POWER_ON in both ports, Common_Mode_Restore_Time in the upstream port and LTR_L1.2_THRESHOLD in
/// both; ASPM L1.2 on, then ASPM back on, upstream first.
pub fn enable(parent: &mut dyn Port, child: &mut dyn Port, t: &mut Timing) -> u32 {
    *t = Timing::default();
    let mut saved = [Saved::default(); 2];
    let mut caps = [0u32; 2];
    for i in 0..2 {
        let p: &mut dyn Port = if i == 0 { &mut *parent } else { &mut *child };
        let (pcie, l1ss) = (p.pcie(), p.l1ss());
        if pcie == 0 || l1ss == 0 || (p.read16(pcie.wrapping_add(PCIE_FLAGS)) & 0xF) < 2 {
            return UNSUPPORTED;
        }
        caps[i] = p.read32(l1ss.wrapping_add(CAP));
        if caps[i] == u32::MAX || caps[i] & CAP_L1PMSS == 0 || caps[i] & CAP_ASPM_L12 == 0 {
            return UNSUPPORTED;
        }
        let dev_cap2 = p.read32(pcie.wrapping_add(DEV_CAP2));
        if dev_cap2 == u32::MAX || dev_cap2 & DEV_CAP2_LTR == 0 {
            return NO_LTR;
        }
        saved[i] = read_saved(p);
        let s = saved[i];
        if s.link == u16::MAX || s.dev2 == u16::MAX || s.ctl1 == u32::MAX || s.ctl2 == u32::MAX {
            return UNSUPPORTED;
        }
        if s.link & LINK_CTL_ASPM_L1 == 0 {
            return L1_OFF;
        }
    }
    let Some(tm) = timing(caps[0], caps[1]) else { return BAD_TIMING };
    *t = tm;

    let parent_fields = CTL1_CM_RESTORE | CTL1_THRESHOLD;
    let configured = |p: &Saved, c: &Saved| {
        p.dev2 & DEV_CTL2_LTR != 0
            && c.dev2 & DEV_CTL2_LTR != 0
            && p.ctl1 & CTL1_ASPM_L12 != 0
            && c.ctl1 & CTL1_ASPM_L12 != 0
            && p.ctl1 & parent_fields == tm.ctl1 & parent_fields
            && c.ctl1 & CTL1_THRESHOLD == tm.ctl1 & CTL1_THRESHOLD
            && p.ctl2 & CTL2_MASK == tm.ctl2
            && c.ctl2 & CTL2_MASK == tm.ctl2
            && p.link & LINK_CTL_ASPM_MASK == saved[0].link & LINK_CTL_ASPM_MASK
            && c.link & LINK_CTL_ASPM_MASK == saved[1].link & LINK_CTL_ASPM_MASK
    };
    if configured(&saved[0], &saved[1]) {
        return ALREADY_ENABLED;
    }

    let (pp, pl) = (parent.pcie(), parent.l1ss());
    let (cp, cl) = (child.pcie(), child.l1ss());
    let (sp, sc) = (saved[0], saved[1]);

    if sp.dev2 & DEV_CTL2_LTR == 0 {
        parent.write16(pp.wrapping_add(DEV_CTL2), sp.dev2 | DEV_CTL2_LTR);
    }
    if sc.dev2 & DEV_CTL2_LTR == 0 {
        child.write16(cp.wrapping_add(DEV_CTL2), sc.dev2 | DEV_CTL2_LTR);
    }
    child.write16(cp.wrapping_add(LINK_CTL), sc.link & !LINK_CTL_ASPM_MASK);
    parent.write16(pp.wrapping_add(LINK_CTL), sp.link & !LINK_CTL_ASPM_MASK);
    child.write32(cl.wrapping_add(CTL1), sc.ctl1 & !CTL1_L12_MASK);
    parent.write32(pl.wrapping_add(CTL1), sp.ctl1 & !CTL1_L12_MASK);
    parent.write32(pl.wrapping_add(CTL2), (sp.ctl2 & !CTL2_MASK) | tm.ctl2);
    child.write32(cl.wrapping_add(CTL2), (sc.ctl2 & !CTL2_MASK) | tm.ctl2);
    // PCI-PM L1.2 keeps its previous setting; only ASPM L1.2 is turned on.
    let parent_ctl1 = (sp.ctl1 & !(CTL1_L12_MASK | parent_fields)) | (tm.ctl1 & parent_fields);
    let child_ctl1 = (sc.ctl1 & !(CTL1_L12_MASK | CTL1_THRESHOLD)) | (tm.ctl1 & CTL1_THRESHOLD);
    parent.write32(pl.wrapping_add(CTL1), parent_ctl1);
    child.write32(cl.wrapping_add(CTL1), child_ctl1);
    parent.write32(pl.wrapping_add(CTL1), parent_ctl1 | CTL1_ASPM_L12 | (sp.ctl1 & CTL1_PCIPM_L12));
    child.write32(cl.wrapping_add(CTL1), child_ctl1 | CTL1_ASPM_L12 | (sc.ctl1 & CTL1_PCIPM_L12));
    parent.write16(pp.wrapping_add(LINK_CTL), sp.link);
    child.write16(cp.wrapping_add(LINK_CTL), sc.link);

    let now = [read_saved(parent), read_saved(child)];
    let answering = child.read32(0) != u32::MAX;
    if answering && configured(&now[0], &now[1]) {
        return ENABLED;
    }

    // restore
    child.write16(cp.wrapping_add(LINK_CTL), sc.link & !LINK_CTL_ASPM_MASK);
    parent.write16(pp.wrapping_add(LINK_CTL), sp.link & !LINK_CTL_ASPM_MASK);
    child.write32(cl.wrapping_add(CTL1), sc.ctl1 & !CTL1_L12_MASK);
    parent.write32(pl.wrapping_add(CTL1), sp.ctl1 & !CTL1_L12_MASK);
    parent.write32(pl.wrapping_add(CTL2), sp.ctl2);
    child.write32(cl.wrapping_add(CTL2), sc.ctl2);
    parent.write32(pl.wrapping_add(CTL1), sp.ctl1);
    child.write32(cl.wrapping_add(CTL1), sc.ctl1);
    child.write16(cp.wrapping_add(DEV_CTL2), sc.dev2);
    parent.write16(pp.wrapping_add(DEV_CTL2), sp.dev2);
    parent.write16(pp.wrapping_add(LINK_CTL), sp.link);
    child.write16(cp.wrapping_add(LINK_CTL), sc.link);
    if answering {
        RESTORED
    } else {
        LINK_LOST
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold() {
        assert_eq!(encode_threshold(0), (0, 0));
        assert_eq!(encode_threshold(1), (0, 1000));
        // 2 us: 2000 ns > 1023, scale 1 (32 ns): 63 rounded up
        assert_eq!(encode_threshold(2), (1, 63));
        assert_eq!(encode_threshold(u32::MAX).0, 5);
        // the example of tests/l1ss.cpp: restore 40 us, T_POWER_ON max(50, 100) = 100 us
        let parent = 0x1F | 40 << 8 | 1 << 16 | 5 << 19;
        let child = 0x15 | 10 << 8 | 2 << 16 | 1 << 19;
        let t = timing(parent, child).unwrap();
        assert_eq!((t.power_on_us, t.common_mode_us, t.threshold_us), (100, 40, 146));
        assert!(timing(3 << 16, 0).is_none());
    }
}
