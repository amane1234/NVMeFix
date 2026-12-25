//! The quirk tables of nvme_quirks.cpp (after Linux' drivers/nvme/host): by PCI vendor and device ID, by the
//! board the SSD is in, and by the model and firmware strings of the Identify Controller data (which the SSD
//! returns, so they are read within their fixed-size fields). Same results as the C++.

// nvme_quirks.hpp
pub const STRIPE_SIZE: u32 = 1 << 0;
pub const IDENTIFY_CNS: u32 = 1 << 1;
pub const DEALLOCATE_ZEROES: u32 = 1 << 2;
pub const DELAY_BEFORE_CHK_RDY: u32 = 1 << 3;
pub const NO_APST: u32 = 1 << 4;
pub const NO_DEEPEST_PS: u32 = 1 << 5;
pub const LIGHTNVM: u32 = 1 << 6;
pub const MEDIUM_PRIO_SQ: u32 = 1 << 7;
pub const IGNORE_DEV_SUBNQN: u32 = 1 << 8;
pub const DISABLE_WRITE_ZEROES: u32 = 1 << 9;
pub const SIMPLE_SUSPEND: u32 = 1 << 10;
pub const APST_BUF_512: u32 = 1 << 25;

/// nvme_id_table: (vendor, device, quirks)
const PCI: &[(u32, u32, u32)] = &[
    (0x8086, 0x0953, STRIPE_SIZE | DEALLOCATE_ZEROES),
    (0x8086, 0x0a53, STRIPE_SIZE | DEALLOCATE_ZEROES),
    (0x8086, 0x0a54, STRIPE_SIZE | DEALLOCATE_ZEROES),
    (0x8086, 0x0a55, STRIPE_SIZE | DEALLOCATE_ZEROES),
    (0x8086, 0xf1a5, NO_DEEPEST_PS | MEDIUM_PRIO_SQ), // Intel 600P/P3100
    (0x8086, 0xf1a6, IGNORE_DEV_SUBNQN),              // Intel 760p/Pro 7600p
    (0x8086, 0x5845, IDENTIFY_CNS | DISABLE_WRITE_ZEROES), // Qemu emulated controller
    (0x1bb1, 0x0100, DELAY_BEFORE_CHK_RDY),           // Seagate Nytro Flash Storage
    (0x1c58, 0x0003, DELAY_BEFORE_CHK_RDY),           // HGST adapter
    (0x1c58, 0x0023, DELAY_BEFORE_CHK_RDY),           // WDC SN200 adapter
    (0x1c5f, 0x0540, DELAY_BEFORE_CHK_RDY),           // Memblaze Pblaze4 adapter
    (0x144d, 0xa821, DELAY_BEFORE_CHK_RDY),           // Samsung PM1725
    (0x144d, 0xa822, DELAY_BEFORE_CHK_RDY),           // Samsung PM1725a
    (0x1d1d, 0x1f1f, LIGHTNVM),                       // LighNVM qemu device
    (0x1d1d, 0x2807, LIGHTNVM),                       // CNEX WL
    (0x1d1d, 0x2601, LIGHTNVM),                       // CNEX Granby
    (0x10ec, 0x5762, IGNORE_DEV_SUBNQN),              // ADATA SX6000LNP
    (0x1cc1, 0x8201, NO_DEEPEST_PS | IGNORE_DEV_SUBNQN), // ADATA SX8200PNP 512GB
    (0x2646, 0x2262, NO_DEEPEST_PS),                  // Kingston SKC2000 NVMe SSD
    (0x1e49, 0x0021, NO_DEEPEST_PS),                  // ZHITAI TiPro5000 NVMe SSD
    (0x1e49, 0x0041, NO_DEEPEST_PS),                  // ZHITAI TiPro7000 NVMe SSD
    (0x025e, 0xf1ac, NO_DEEPEST_PS),                  // Solidigm P44 Pro SSDPFKKW020X7
    (0x126f, 0x1001, NO_DEEPEST_PS | IGNORE_DEV_SUBNQN), // Silicon Motion generic
    (0x126f, 0x2262, NO_DEEPEST_PS),                  // Silicon Motion generic
    (0x15b7, 0x5009, NO_DEEPEST_PS),                  // Sandisk SN550
    (0x1344, 0x6001, APST_BUF_512),                   // Micron 2100AI/AT NVMe SSD
    // Linux lists the Kingston A2000 (0x2646, 0x2263) here; see CORE for its broken firmware
];

/// The quirks of nvme_id_table for a PCI vendor and device ID
pub fn pci(vendor: u32, device: u32) -> u32 {
    PCI.iter().filter(|e| e.0 == vendor && e.1 == device).fold(0, |q, e| q | e.2)
}

/// check_vendor_combination_bug(): Samsung SSDs that misbehave in particular Dell laptops and ASUS boards, and a
/// Lenovo board where any SSD does. The
/// OEM strings are None when they were not found, otherwise the bytes before their NUL.
pub fn board(vendor: u32, device: u32, oem_vendor: Option<&[u8]>, oem_product: Option<&[u8]>, oem_board: Option<&[u8]>) -> u32 {
    let mut quirks = 0;
    if vendor == 0x144d && device == 0xa802 && oem_product.is_some() && oem_vendor.is_some() {
        // SM951, PM951 and 950 PRO drop off the bus with APST in their deepest state in two Dell laptops
        let product = oem_product.unwrap_or_default();
        if oem_vendor == Some(b"Dell Inc.") && (product == b"XPS 15 9550" || product == b"Precision 5510") {
            quirks |= NO_DEEPEST_PS;
        }
    } else if vendor == 0x144d && device == 0xa804 && oem_vendor.is_some() && oem_board.is_some() {
        // 960 EVO drops off the bus after suspend on these ASUS boards
        let board = oem_board.unwrap_or_default();
        if oem_vendor == Some(b"ASUSTeK COMPUTER INC.") && (board == b"PRIME B350M-A" || board == b"PRIME Z370-A") {
            quirks |= NO_APST;
        }
    }
    // the SSD drops off the bus after hours of idle on a Lenovo N60z board
    if oem_board == Some(b"LXKT-ZXEG-N6") {
        quirks |= NO_APST;
    }
    quirks
}

/// core_quirks: (vendor, model, firmware, quirks); None matches anything
type CoreQuirk = (u16, Option<&'static [u8]>, Option<&'static [u8]>, u32);
const CORE: &[CoreQuirk] = &[
    // This Toshiba device seems to die using any APST states
    (0x1179, Some(b"THNSF5256GPUK TOSHIBA"), None, NO_APST),
    // LiteON CL1-3D*-Q11 firmware with a race in suspend to idle
    (0x14a4, None, Some(b"22301111"), SIMPLE_SUSPEND),
    // Kingston E8FK11.T: no interrupt after resume from suspend to idle
    (0x2646, None, Some(b"E8FK11"), SIMPLE_SUSPEND),
    // Kingston A2000 with 5Z42105 firmware hangs in the deepest power state
    (0x2646, None, Some(b"S5Z42105"), NO_DEEPEST_PS),
    // Kioxia CD6-V Series / HPE PE8030 times out under load
    (0x1e0f, Some(b"KCD6XVUL6T40"), None, NO_APST),
    // the external Samsung X5 shares the PCI ID of the 970 EVO Plus
    (0x144d, Some(b"Samsung Portable SSD X5"), None, NO_DEEPEST_PS),
];

/// id_ctrl_match(): the table string, then only spaces to the end of the identify field
fn id_match(s: Option<&[u8]>, field: &[u8]) -> bool {
    let Some(s) = s else { return true };
    s.len() <= field.len() && field.starts_with(s) && field[s.len()..].iter().all(|&b| b == b' ')
}

/// The quirks of core_quirks for the identify data's PCI vendor ID, model number (40 bytes) and firmware
/// revision (8 bytes), all padded with spaces
pub fn core(vid: u16, mn: &[u8], fr: &[u8]) -> u32 {
    CORE.iter()
        .filter(|e| (e.0 == 0 || e.0 == vid) && id_match(e.1, mn) && id_match(e.2, fr))
        .fold(0, |q, e| q | e.3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field<const N: usize>(s: &[u8]) -> [u8; N] {
        let mut f = [b' '; N];
        f[..s.len()].copy_from_slice(s);
        f
    }

    #[test]
    fn tables() {
        assert_eq!(pci(0x8086, 0xf1a5), NO_DEEPEST_PS | MEDIUM_PRIO_SQ);
        assert_eq!(pci(0x8086, 0xf1a4), 0);
        assert_eq!(board(0x144d, 0xa802, Some(b"Dell Inc."), Some(b"XPS 15 9550"), None), NO_DEEPEST_PS);
        assert_eq!(board(0x144d, 0xa802, Some(b"Dell Inc."), None, None), 0);
        assert_eq!(board(0x144d, 0xa804, Some(b"ASUSTeK COMPUTER INC."), None, Some(b"PRIME Z370-A")), NO_APST);
        assert_eq!(board(0x15b7, 0x5009, None, None, Some(b"LXKT-ZXEG-N6")), NO_APST);
        assert_eq!(pci(0x15b7, 0x5009), NO_DEEPEST_PS);
        assert_eq!(pci(0x1344, 0x6001), APST_BUF_512);
        assert_eq!(core(0x2646, &field::<40>(b"A2000"), &field::<8>(b"S5Z42105")), NO_DEEPEST_PS);
        // the firmware field must hold only spaces after the string
        assert_eq!(core(0x2646, &field::<40>(b"A2000"), &field::<8>(b"S5Z42106")), 0);
        assert_eq!(core(0x2646, &field::<40>(b"x"), &field::<8>(b"E8FK11.T")), 0);
        assert_eq!(core(0x2646, &field::<40>(b"x"), &field::<8>(b"E8FK11")), SIMPLE_SUSPEND);
        assert_eq!(core(0x1179, &field::<40>(b"THNSF5256GPUK TOSHIBA"), &field::<8>(b"")), NO_APST);
    }
}
