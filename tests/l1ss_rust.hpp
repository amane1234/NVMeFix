// Runs l1ss.cpp against NVMeFixCoreRust: included before l1ss.cpp (check_l1ss.py), it routes
// L1SS::enableASPML12() to nvmefix_l1ss_enable() through the simulated ports.
#include "pcie_l1ss.hpp"
#include "nvmefix_core.h"

namespace L1SS {
template <typename Port>
Result enableASPML12Rust(Port& parent, Port& child, Timing& t) {
	auto port = [](Port& p) {
		return nvmefix_l1ss_port {
			&p, p.pcie, p.l1ss,
			[](void* c, uint16_t off) { return static_cast<Port*>(c)->read16(off); },
			[](void* c, uint16_t off) { return static_cast<Port*>(c)->read32(off); },
			[](void* c, uint16_t off, uint16_t v) { static_cast<Port*>(c)->write16(off, v); },
			[](void* c, uint16_t off, uint32_t v) { static_cast<Port*>(c)->write32(off, v); },
		};
	};
	auto p = port(parent), c = port(child);
	nvmefix_l1ss_timing rt {};
	auto r = static_cast<Result>(nvmefix_l1ss_enable(&p, &c, &rt));
	t.ctl1 = rt.ctl1; t.ctl2 = rt.ctl2; t.thresholdUs = rt.threshold_us; t.powerOnUs = rt.power_on_us;
	t.commonModeUs = rt.common_mode_us;
	return r;
}
}
#define enableASPML12 enableASPML12Rust
