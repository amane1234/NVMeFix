//
// @file nvmefix_core.h
//
// NVMeFix
//
// The parts of NVMeFix that compute on data from the SSD and its PCIe link, implemented in Rust
// (NVMeFixCoreRust, linked as target/obj/nvmefix_core.o): the APST table and operational power states from the
// Identify Controller data, the Host Memory Buffer plan, the quirk tables, and the ASPM L1.2 timing and register sequence of pcie_l1ss.hpp.
// A build with NVMEFIX_RUST=NO keeps the C++ (NVMEFIX_RUST_NO is then defined). tests/check_core.py compares
// the two.
//

#ifndef nvmefix_core_h
#define nvmefix_core_h

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if !defined(NVMEFIX_RUST_NO)
#define NVMEFIX_RUST 1
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* The APST table of configureAPST() */
typedef struct {
	uint64_t entries[32]; /* struct nvme_feat_auto_pst */
	int32_t max_ps;       /* the deepest target state, -1 for none: APST off */
	uint32_t reserved;
	uint64_t max_lat_us;  /* the longest round trip latency of the targets */
} nvmefix_apst;

/* The idle times of the APST table: Linux' two tiers, or the legacy formula (the round trip latency / 20, at
 * least min_idle_ms) when the primary timeout or tolerance is 0. A secondary timeout of 0 disables that tier. */
typedef struct {
	uint64_t primary_timeout_ms, secondary_timeout_ms;
	uint64_t primary_latency_tol_us, secondary_latency_tol_us;
	uint64_t min_idle_ms;
} nvmefix_apst_policy;

/* id_ctrl: the Identify Controller data (struct nvme_id_ctrl, size bytes). false, with an empty table, for a
 * buffer shorter than 4096 bytes, an NPSS of 32 or more, or a NULL policy. */
bool nvmefix_apst_table(const uint8_t *id_ctrl, size_t size, bool no_deepest_ps, uint64_t latency_limit_us,
						const nvmefix_apst_policy *policy, nvmefix_apst *out);

/* The operational power states from the lowest-power to the highest into states[32]: their number, -1 for
 * invalid identify data. */
int32_t nvmefix_operational_states(const uint8_t *id_ctrl, size_t size, uint8_t *states);

/* The Host Memory Buffer to allocate for an SSD: size bytes (min_size at least) in chunks of max_chunk, halved
 * down to min_chunk while the allocation fails, and max_descs chunks at most */
#define NVMEFIX_HMB_MAX_DESCS 512
typedef struct {
	uint64_t size, min_size, max_chunk, min_chunk;
	uint32_t max_descs, reserved;
} nvmefix_hmb_plan;

/* struct nvme_host_mem_buf_desc */
typedef struct {
	uint64_t addr;
	uint32_t pages, reserved;
} nvmefix_hmb_desc;

/* false, with a zeroed plan, when the SSD wants no buffer or needs more than max_bytes */
bool nvmefix_hmb_plan_for(const uint8_t *id_ctrl, size_t size, uint64_t max_bytes, nvmefix_hmb_plan *out);
/* false, with a zeroed descriptor, unless the range is made of whole 4096 byte pages */
bool nvmefix_hmb_describe(uint64_t addr, uint64_t size, nvmefix_hmb_desc *out);

/* The quirk tables of nvme_quirks.cpp. The OEM strings are NUL-terminated in buffers of size bytes, NULL when
 * not found; mn and fr are the identify fields (40 and 8 bytes, padded with spaces). */
uint32_t nvmefix_pci_quirks(uint32_t vendor, uint32_t device);
uint32_t nvmefix_board_quirks(uint32_t vendor, uint32_t device, const char *oem_vendor, const char *oem_product,
							  const char *oem_board, size_t size);
uint32_t nvmefix_core_quirks(uint16_t vid, const char *mn, size_t mn_size, const char *fr, size_t fr_size);

/* L1SS::Timing */
typedef struct {
	uint32_t ctl1, ctl2, threshold_us, power_on_us, common_mode_us;
} nvmefix_l1ss_timing;

/* One end of the link for nvmefix_l1ss_enable(): capability offsets and configuration space accessors */
typedef struct {
	void *ctx;
	uint16_t pcie, l1ss;
	uint16_t (*read16)(void *ctx, uint16_t off);
	uint32_t (*read32)(void *ctx, uint16_t off);
	void (*write16)(void *ctx, uint16_t off, uint16_t value);
	void (*write32)(void *ctx, uint16_t off, uint32_t value);
} nvmefix_l1ss_port;

/* L1SS::enableASPML12(): returns an L1SS::Result */
uint32_t nvmefix_l1ss_enable(nvmefix_l1ss_port *parent, nvmefix_l1ss_port *child, nvmefix_l1ss_timing *timing);

#ifdef __cplusplus
}
#endif

#endif /* nvmefix_core_h */
