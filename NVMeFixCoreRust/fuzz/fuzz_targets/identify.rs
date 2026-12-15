//! cargo +nightly fuzz run identify: any Identify Controller data (as the SSD returns it), latency limit and
//! quirks must give a table without a panic (a trap in the kext), with targets only among the reported states.
#![no_main]
use libfuzzer_sys::fuzz_target;
use nvmefix_core::{apst, quirks};

fuzz_target!(|d: (bool, u64, u8, &[u8])| {
    let (no_deepest, limit, min_idle, data) = d;
    let mut id = vec![0u8; apst::ID_CTRL_SIZE];
    // the fuzzer's bytes over the start (vendor, model, firmware, npss) and the power state descriptors
    for (i, b) in data.iter().enumerate() {
        let off = if i < 512 { i } else { 2048 + (i - 512) % 1024 };
        id[off] = *b;
    }
    if let Some(t) = apst::table(&id, no_deepest, limit, min_idle as u64) {
        let npss = id[263] as usize;
        assert!(t.entries[npss + 1..].iter().all(|&e| e == 0));
        assert!(t.max_ps <= npss as i32);
        let mut ops = [0u8; apst::MAX_STATES];
        let n = apst::operational(&id, &mut ops).unwrap();
        assert!(n <= npss + 1);
    }
    let _ = quirks::core(u16::from_le_bytes([id[0], id[1]]), &id[24..64], &id[64..72]);
});
