//! The power states of the Identify Controller data (struct nvme_id_ctrl), which the SSD returns:
//!   - the Autonomous Power State Transition table of configureAPST() (nvme_apst.cpp, after Linux'
//!     nvme_configure_apst()),
//!   - the operational power states that PM::registerPowerStates() (nvme_pm.cpp) publishes to IOPM.
//!
//! Every field is read from the 4096-byte identify buffer at its offset, after a check that NPSS names a power
//! state descriptor that exists (handleController() rejects the data otherwise too). Same results as the C++.

/// sizeof(struct nvme_id_ctrl)
pub const ID_CTRL_SIZE: usize = 4096;
const NPSS: usize = 263;
const PSD: usize = 2048;
const PSD_SIZE: usize = 32;
pub const MAX_STATES: usize = 32;
/// NVME_PS_FLAGS_NON_OP_STATE
const NON_OP_STATE: u8 = 1 << 1;

/// A power state descriptor's fields the plugin uses
#[derive(Clone, Copy)]
struct State {
    flags: u8,
    entry_lat: u32,
    exit_lat: u32,
}

/// NPSS (the index of the lowest-power state) and the descriptors, or None for a short buffer or NPSS >= 32
fn states(id: &[u8]) -> Option<(usize, [State; MAX_STATES])> {
    if id.len() < ID_CTRL_SIZE {
        return None;
    }
    let npss = id[NPSS] as usize;
    if npss >= MAX_STATES {
        return None;
    }
    let mut s = [State { flags: 0, entry_lat: 0, exit_lat: 0 }; MAX_STATES];
    for (i, st) in s.iter_mut().enumerate() {
        let d = &id[PSD + i * PSD_SIZE..PSD + (i + 1) * PSD_SIZE];
        st.flags = d[3];
        st.entry_lat = u32::from_le_bytes([d[4], d[5], d[6], d[7]]);
        st.exit_lat = u32::from_le_bytes([d[8], d[9], d[10], d[11]]);
    }
    Some((npss, s))
}

/// nvmefix_apst in nvmefix_core.h
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Apst {
    /// struct nvme_feat_auto_pst: an idle time (ms, bits 31:8) and target state (bits 7:3) per state
    pub entries: [u64; MAX_STATES],
    /// the deepest state used as a target, -1 for none (APST off)
    pub max_ps: i32,
    pub reserved: u32,
    /// the longest entry + exit latency of the targets, for the log
    pub max_lat_us: u64,
}

impl Default for Apst {
    fn default() -> Self {
        Apst { entries: [0; MAX_STATES], max_ps: -1, reserved: 0, max_lat_us: 0 }
    }
}

/// nvmefix_apst_policy in nvmefix_core.h: how long the controller idles before it enters a state
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub primary_timeout_ms: u64,
    pub secondary_timeout_ms: u64,
    pub primary_latency_tol_us: u64,
    pub secondary_latency_tol_us: u64,
    /// the shortest idle time of the legacy formula
    pub min_idle_ms: u64,
}

impl Policy {
    /// Linux' two tiers, or the legacy formula without a primary timeout or tolerance
    fn tiered(&self) -> bool {
        self.primary_timeout_ms != 0 && self.primary_latency_tol_us != 0
    }

    /// The tier (1 or 2) of a round trip latency and its idle time, None for a state that is too slow
    fn tier(&self, total_latency_us: u64) -> Option<(u32, u64)> {
        if total_latency_us <= self.primary_latency_tol_us {
            Some((1, self.primary_timeout_ms))
        } else if self.secondary_timeout_ms != 0 && total_latency_us <= self.secondary_latency_tol_us {
            Some((2, self.secondary_timeout_ms))
        } else {
            None
        }
    }

    /// Latency / 20; no reported latency would give an idle time of 0, so the minimum applies.
    fn legacy(&self, total_latency_us: u64) -> u64 {
        total_latency_us.div_ceil(20).max(self.min_idle_ms)
    }
}

/// The APST table for a controller that may use APST. no_deepest: NVME_QUIRK_NO_DEEPEST_PS. A state is a target
/// when it is non-operational, its exit latency is within latency_limit_us and the policy has an idle time for
/// its round trip latency. Each tier is used once, by the deepest state that fits it (Linux'
/// nvme_apst_get_transition_time()). None for identify data without a valid NPSS.
pub fn table(id: &[u8], no_deepest: bool, latency_limit_us: u64, policy: &Policy) -> Option<Apst> {
    let (npss, psd) = states(id)?;
    let mut t = Apst::default();
    let mut target = 0u64;
    let mut last_tier = u32::MAX;

    // From the lowest-power state to the highest: lower-numbered states use more power.
    for state in (0..=npss).rev() {
        if target != 0 {
            t.entries[state] = target;
        }
        // Don't allow transitions to the deepest state if it's quirked off.
        if state == npss && no_deepest {
            continue;
        }
        // Only a non-operational state is a useful target for higher-power states.
        if psd[state].flags & NON_OP_STATE == 0 {
            continue;
        }
        let exit_latency_us = psd[state].exit_lat as u64;
        if exit_latency_us > latency_limit_us {
            continue;
        }
        let total_latency_us = exit_latency_us + psd[state].entry_lat as u64;
        let transition_ms = if policy.tiered() {
            match policy.tier(total_latency_us) {
                // from the lowest-power state up, a tier is only followed by a faster one
                Some((tier, ms)) if tier < last_tier => {
                    last_tier = tier;
                    ms
                }
                _ => continue,
            }
        } else {
            policy.legacy(total_latency_us)
        };
        let transition_ms = transition_ms.min((1 << 24) - 1);
        target = ((state as u64) << 3) | (transition_ms << 8);
        if t.max_ps == -1 {
            t.max_ps = state as i32;
        }
        t.max_lat_us = t.max_lat_us.max(total_latency_us);
    }
    Some(t)
}

/// The operational states from the lowest-power to the highest (the order of the IOPM states 1..), into out.
/// Their number, or None for identify data without a valid NPSS.
pub fn operational(id: &[u8], out: &mut [u8; MAX_STATES]) -> Option<usize> {
    let (npss, psd) = states(id)?;
    let mut n = 0;
    for state in (0..=npss).rev() {
        if psd[state].flags & NON_OP_STATE == 0 {
            out[n] = state as u8;
            n += 1;
        }
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(npss: u8, states: &[(u8, u32, u32)]) -> Vec<u8> {
        let mut v = vec![0u8; ID_CTRL_SIZE];
        v[NPSS] = npss;
        for (i, &(flags, entry, exit)) in states.iter().enumerate() {
            let d = PSD + i * PSD_SIZE;
            v[d + 3] = flags;
            v[d + 4..d + 8].copy_from_slice(&entry.to_le_bytes());
            v[d + 8..d + 12].copy_from_slice(&exit.to_le_bytes());
        }
        v
    }

    const LEGACY: Policy = Policy {
        primary_timeout_ms: 0,
        secondary_timeout_ms: 2000,
        primary_latency_tol_us: 15_000,
        secondary_latency_tol_us: 100_000,
        min_idle_ms: 100,
    };
    const LINUX: Policy = Policy { primary_timeout_ms: 100, ..LEGACY };

    #[test]
    fn two_tiers() {
        // WD SN580: round trips of 4, 16 and 201 ms
        let op = (0, 0, 0);
        let d = id(5, &[op, op, op, (2, 1500, 2500), (2, 10000, 6000), (2, 176_000, 25_000)]);
        let t = table(&d, false, 100_000, &LINUX).unwrap();
        assert_eq!(t.entries[..6], [3 << 3 | 100 << 8, 3 << 3 | 100 << 8, 3 << 3 | 100 << 8, 4 << 3 | 2000 << 8, 0, 0]);
        assert_eq!((t.max_ps, t.max_lat_us), (4, 16_000));
        // a wider secondary tolerance: PS5 takes the tier, PS4 is skipped
        let t = table(&d, false, 100_000, &Policy { secondary_latency_tol_us: 250_000, ..LINUX }).unwrap();
        assert_eq!((t.max_ps, t.entries[3], t.entries[4]), (5, 5 << 3 | 2000 << 8, 5 << 3 | 2000 << 8));
        // no secondary tier, then no state within a tolerance
        let t = table(&d, false, 100_000, &Policy { secondary_timeout_ms: 0, ..LINUX }).unwrap();
        assert_eq!((t.max_ps, t.entries[0], t.entries[3]), (3, 3 << 3 | 100 << 8, 0));
        let narrow = Policy { primary_latency_tol_us: 1000, secondary_latency_tol_us: 2000, ..LINUX };
        assert_eq!(table(&d, false, 100_000, &narrow), Some(Apst::default()));
        // two states within the primary tolerance: only the deeper one is used
        let d = id(3, &[op, op, (2, 100, 100), (2, 2000, 2000)]);
        let t = table(&d, false, 100_000, &LINUX).unwrap();
        assert_eq!(t.entries[..4], [3 << 3 | 100 << 8, 3 << 3 | 100 << 8, 3 << 3 | 100 << 8, 0]);
        // a zero tolerance selects the legacy formula, too
        let zero = Policy { primary_latency_tol_us: 0, ..LINUX };
        assert_eq!(table(&d, false, 100_000, &zero), table(&d, false, 100_000, &LEGACY));
    }

    #[test]
    fn samsung_like() {
        // PS0-2 operational, PS3 (entry 2000, exit 1200) and PS4 (entry 500, exit 9500) non-operational
        let d = id(4, &[(0, 0, 0), (0, 0, 0), (0, 0, 0), (2, 2000, 1200), (2, 500, 9500)]);
        let t = table(&d, false, 100_000, &LEGACY).unwrap();
        assert_eq!(t.max_ps, 4);
        // PS3 goes to PS4 after 500 ms (10000 / 20); PS0-2 go to PS3 after 160 ms (3200 / 20)
        assert_eq!(t.entries[3], 4 << 3 | 500 << 8);
        assert_eq!(t.entries[0], 3 << 3 | 160 << 8);
        assert_eq!(t.entries[4], 0);
        assert_eq!(t.max_lat_us, 10000);
        // a tight limit leaves only PS3, which gets the 100 ms minimum
        let t = table(&d, false, 2000, &LEGACY).unwrap();
        assert_eq!((t.max_ps, t.entries[0], t.entries[3]), (3, 3 << 3 | 160 << 8, 0));
        let t = table(&d, true, 100_000, &LEGACY).unwrap();
        assert_eq!(t.max_ps, 3);
        let mut ops = [0u8; MAX_STATES];
        assert_eq!(operational(&d, &mut ops), Some(3));
        assert_eq!(&ops[..3], &[2, 1, 0]);
        // invalid NPSS or a short buffer
        assert!(table(&id(32, &[]), false, 1, &LEGACY).is_none());
        assert!(table(&d[..4095], false, 1, &LEGACY).is_none());
    }
}
