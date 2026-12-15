//! cargo +nightly fuzz run l1ss: any configuration spaces of the two ports must run the sequence without a
//! panic, and every access must stay inside the 4 KiB configuration space.
#![no_main]
use libfuzzer_sys::fuzz_target;
use nvmefix_core::l1ss::{self, Port};

struct Sim {
    pcie: u16,
    l1ss: u16,
    space: Vec<u8>,
}

impl Port for Sim {
    fn pcie(&self) -> u16 { self.pcie }
    fn l1ss(&self) -> u16 { self.l1ss }
    fn read16(&mut self, off: u16) -> u16 {
        let o = off as usize;
        assert!(o + 2 <= 0x1000);
        u16::from_le_bytes([self.space[o], self.space[o + 1]])
    }
    fn read32(&mut self, off: u16) -> u32 {
        let o = off as usize;
        assert!(o + 4 <= 0x1000);
        u32::from_le_bytes([self.space[o], self.space[o + 1], self.space[o + 2], self.space[o + 3]])
    }
    fn write16(&mut self, off: u16, v: u16) {
        let o = off as usize;
        assert!(o + 2 <= 0x1000);
        self.space[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
    fn write32(&mut self, off: u16, v: u32) {
        let o = off as usize;
        assert!(o + 4 <= 0x1000);
        self.space[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
}

fuzz_target!(|d: (u8, u16, u8, u16, &[u8])| {
    let (pp, pl, cp, cl, data) = d;
    // the offsets PCIPort::find() accepts: PCI Express capability below 0xD6, L1 PM Substates 0x100..0xFF0
    let mk = |pcie: u8, l1ss: u16, half: &[u8]| {
        let mut space = vec![0u8; 0x1000];
        for (i, b) in half.iter().enumerate() {
            space[(i * 7) % 0x1000] ^= *b;
        }
        Sim { pcie: (pcie as u16 % 0xD6) & !3, l1ss: 0x100 + (l1ss % 0xEF0) & !3, space }
    };
    let (a, b) = data.split_at(data.len() / 2);
    let mut parent = mk(pp, pl, a);
    let mut child = mk(cp, cl, b);
    let mut t = l1ss::Timing::default();
    let r = l1ss::enable(&mut parent, &mut child, &mut t);
    assert!(r <= l1ss::LINK_LOST);
});
