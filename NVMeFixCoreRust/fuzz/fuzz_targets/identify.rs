//! cargo +nightly fuzz run identify: any Identify Controller data (as the SSD returns it), latency limit, APST
//! policy and quirks must give a table without a panic (a trap in the kext), with targets only among the reported states.
#![no_main]
use libfuzzer_sys::fuzz_target;
use nvmefix_core::{apst, hmb, quirks};

fuzz_target!(|d: (bool, u64, [u64; 4], u8, &[u8])| {
    let (no_deepest, limit, tiers, min_idle, data) = d;
    let mut id = vec![0u8; apst::ID_CTRL_SIZE];
    // the fuzzer's bytes over the start (vendor, model, firmware, npss) and the power state descriptors
    for (i, b) in data.iter().enumerate() {
        let off = if i < 512 { i } else { 2048 + (i - 512) % 1024 };
        id[off] = *b;
    }
    let policy = apst::Policy {
        primary_timeout_ms: tiers[0],
        secondary_timeout_ms: tiers[1],
        primary_latency_tol_us: tiers[2],
        secondary_latency_tol_us: tiers[3],
        min_idle_ms: min_idle as u64,
    };
    if let Some(t) = apst::table(&id, no_deepest, limit, &policy) {
        let npss = id[263] as usize;
        assert!(t.entries[npss + 1..].iter().all(|&e| e == 0));
        assert!(t.max_ps <= npss as i32);
        let mut ops = [0u8; apst::MAX_STATES];
        let n = apst::operational(&id, &mut ops).unwrap();
        assert!(n <= npss + 1);
    }
    if let Some(p) = hmb::plan(&id, limit) {
        assert!(p.size <= limit && p.size >= p.min_size && p.min_chunk <= p.size && p.min_chunk <= p.max_chunk);
        assert!(p.max_descs <= hmb::MAX_DESCS && p.max_chunk * p.max_descs as u64 >= p.size);
    }
    let _ = quirks::core(u16::from_le_bytes([id[0], id[1]]), &id[24..64], &id[64..72]);
});
