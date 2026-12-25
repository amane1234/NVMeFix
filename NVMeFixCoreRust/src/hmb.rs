//! The Host Memory Buffer (HMB) the SSD asks for in the Identify Controller data (after Linux'
//! nvme_setup_host_mem() and nvme_alloc_host_mem()), and the descriptors that tell it where the memory is. The
//! SSD writes to these addresses on its own, so a descriptor is only made for whole, page aligned ranges.
//! Same results as the C++ of nvme_hmb.cpp.

use crate::apst::ID_CTRL_SIZE;

const HMPRE: usize = 272;
const HMMIN: usize = 276;
const HMMINDS: usize = 332;
const HMMAXD: usize = 336;
/// The controller page size the plugin requires (CC.MPS = 0)
pub const PAGE: u64 = 4096;
/// Entries of the descriptor list (two pages)
pub const MAX_DESCS: u32 = 512;
/// The largest chunk Linux tries (MAX_ORDER pages), used unless the descriptors would not suffice
const CHUNK: u64 = 4 << 20;
/// Below this the allocation gives up, unless the whole buffer is smaller
const SMALL_CHUNK: u64 = 64 << 10;
/// The largest limit accepted, which also bounds every sum below
const LIMIT: u64 = 1 << 30;

/// nvmefix_hmb_plan in nvmefix_core.h
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// bytes to allocate, and the least the SSD can use
    pub size: u64,
    pub min_size: u64,
    /// allocate chunks of max_chunk bytes, halved down to min_chunk while that fails
    pub max_chunk: u64,
    pub min_chunk: u64,
    pub max_descs: u32,
    pub reserved: u32,
}

/// nvmefix_hmb_desc in nvmefix_core.h (struct nvme_host_mem_buf_desc)
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Desc {
    pub addr: u64,
    pub pages: u32,
    pub reserved: u32,
}

/// None when the SSD wants no buffer, needs more than max_bytes, or cannot use one within MAX_DESCS
pub fn plan(id: &[u8], max_bytes: u64) -> Option<Plan> {
    if id.len() < ID_CTRL_SIZE {
        return None;
    }
    let u32_at = |o: usize| u32::from_le_bytes([id[o], id[o + 1], id[o + 2], id[o + 3]]) as u64;
    let preferred = u32_at(HMPRE) * PAGE;
    let min_size = u32_at(HMMIN) * PAGE;
    let min_desc = (u32_at(HMMINDS) * PAGE).max(PAGE);
    let max_descs = match u16::from_le_bytes([id[HMMAXD], id[HMMAXD + 1]]) as u32 {
        0 => MAX_DESCS,
        n => n.min(MAX_DESCS),
    };
    let max = max_bytes.min(LIMIT) & !(PAGE - 1);
    if preferred == 0 || min_size > max {
        return None;
    }
    let size = preferred.min(max).max(min_size);
    if size < min_desc {
        return None;
    }
    let min_chunk = min_desc.max(SMALL_CHUNK.min(size));
    let max_chunk = CHUNK.max(min_chunk).max(size.div_ceil(max_descs as u64)).next_power_of_two();
    Some(Plan { size, min_size, max_chunk, min_chunk, max_descs, reserved: 0 })
}

/// The descriptor of a range, None unless it is made of whole pages that end within the address space
pub fn desc(addr: u64, size: u64) -> Option<Desc> {
    if addr == 0 || size == 0 || (addr | size) & (PAGE - 1) != 0 || addr.checked_add(size).is_none() {
        return None;
    }
    Some(Desc { addr, pages: u32::try_from(size / PAGE).ok()?, reserved: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    fn id(hmpre: u32, hmmin: u32, hmminds: u32, hmmaxd: u16) -> Vec<u8> {
        let mut v = vec![0u8; ID_CTRL_SIZE];
        v[HMPRE..HMPRE + 4].copy_from_slice(&hmpre.to_le_bytes());
        v[HMMIN..HMMIN + 4].copy_from_slice(&hmmin.to_le_bytes());
        v[HMMINDS..HMMINDS + 4].copy_from_slice(&hmminds.to_le_bytes());
        v[HMMAXD..HMMAXD + 2].copy_from_slice(&hmmaxd.to_le_bytes());
        v
    }

    #[test]
    fn plans() {
        // 64 MiB wanted, 8 MiB needed
        let p = plan(&id(16384, 2048, 0, 0), 128 * MB).unwrap();
        assert_eq!((p.size, p.min_size, p.max_chunk, p.min_chunk, p.max_descs), (64 * MB, 8 * MB, 4 * MB, 64 << 10, 512));
        // capped at the limit; a limit below the minimum, or of 0, leaves the buffer off
        assert_eq!(plan(&id(51200, 2048, 0, 0), 128 * MB).unwrap().size, 128 * MB);
        assert_eq!(plan(&id(16384, 2048, 0, 0), 4 * MB), None);
        assert_eq!(plan(&id(16384, 0, 0, 0), 0), None);
        // no buffer wanted, short data
        assert_eq!(plan(&id(0, 0, 0, 0), 128 * MB), None);
        assert_eq!(plan(&id(1, 0, 0, 0)[..4095], 128 * MB), None);
        // few descriptors need larger chunks, a large minimum descriptor too
        assert_eq!(plan(&id(16384, 2048, 0, 4), 128 * MB).unwrap().max_chunk, 16 * MB);
        assert_eq!(plan(&id(16384, 2048, 1280, 0), 128 * MB).unwrap().min_chunk, 5 * MB);
        assert_eq!(plan(&id(1, 1, 2, 0), 128 * MB), None);
        // the largest values do not overflow
        assert_eq!(plan(&id(u32::MAX, 0, 0, 1), u64::MAX).unwrap().size, LIMIT);
        assert_eq!(plan(&id(u32::MAX, 0, u32::MAX, 1), u64::MAX), None);
    }

    #[test]
    fn descriptors() {
        assert_eq!(desc(0x1_0000_0000, 4 * MB), Some(Desc { addr: 0x1_0000_0000, pages: 1024, reserved: 0 }));
        for (addr, size) in [(0, 4096), (4096, 0), (4097, 4096), (4096, 4095), (u64::MAX - 4095, 8192), (4096, 1 << 45)] {
            assert_eq!(desc(addr, size), None);
        }
    }
}
