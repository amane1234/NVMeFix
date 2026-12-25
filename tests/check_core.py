"""Compare NVMeFixCoreRust with the C++ it replaced (the NVMEFIX_RUST_NO code of the sources, taken from the
files as they are), under ASan/UBSan: the APST table, operational states and HMB plan on random identify data, the quirk
tables on every listed and random ID and string, and the ASPM L1.2 sequence, access by access, on random
configuration spaces. Needs cargo (rustup) on PATH."""
from pathlib import Path
import re
import subprocess
import tempfile

tests = Path(__file__).resolve().parent
root = tests.parent
source = root / "NVMeFix"
crate = root / "NVMeFixCoreRust"


def text(name):
    return (source / name).read_text()


def between(s, first, following, start=0):
    i = s.index(first, start)
    return s[i:s.index(following, i + len(first))]


def fallback(s, marker):
    """The #else branch of the #if defined(NVMEFIX_RUST) block that contains marker"""
    i = s.index(marker)
    start = s.rindex("#if defined(NVMEFIX_RUST)", 0, i)
    els = s.index("#else\n", start) + len("#else\n")
    return s[els:s.index("#endif", els)]


apst = text("nvme_apst.cpp")
pm = text("nvme_pm.cpp")
hmb = text("nvme_hmb.cpp")
quirks = text("nvme_quirks.cpp")
quirks_hpp = text("nvme_quirks.hpp")

generated = "\n".join([
    "namespace NVMe {",
    between(quirks_hpp, "enum nvme_quirks", "\n};\n") + "\n};",
    between(quirks_hpp, "template <typename T>\nconstexpr nvme_quirks operator|(", "using mn_ref_t"),
    "using mn_ref_t = const char(&)[40];\nusing fr_ref_t = const char(&)[8];",
    # nvme_id_table and its loop
    between(quirks, "struct pci_device_id {", "\n};\n") + "\n};",
    between(quirks, "static constexpr struct pci_device_id nvme_id_table[] = {", "\n};\n") + "\n};",
    "static unsigned refPciQuirks(uint32_t vendor, uint32_t device) {\n\tunsigned ret = NVME_QUIRK_NONE;\n"
    + fallback(quirks, "nvmefix_pci_quirks(vendor, device)") + "\treturn ret;\n}",
    # check_vendor_combination_bug's comparisons
    "static unsigned refBoardQuirks(uint32_t vendor, uint32_t device, const char* vendorName, const char* productName,\n"
    "\t\tconst char* boardName, bool foundVendor, bool foundProduct, bool foundBoard) {\n\tunsigned ret = NVME_QUIRK_NONE;\n"
    + fallback(quirks, "nvmefix_board_quirks(vendor, device") + "\treturn ret;\n}",
    # core quirks
    between(quirks, "struct nvme_core_quirk_entry {", "nvme_quirks quirksForController(uint16_t vid").replace("#endif", ""),
    "static unsigned refCoreQuirks(uint16_t vid, mn_ref_t mn, fr_ref_t fr) {\n\tunsigned ret {NVME_QUIRK_NONE};\n"
    + fallback(quirks, "nvmefix_core_quirks(vid, mn") + "\treturn ret;\n}",
    "}",
    # the APST loop of configureAPST()
    "struct RefEntry {\n\tunsigned long long quirks;\n\tuint64_t apst_primary_timeout_ms, apst_secondary_timeout_ms,\n"
    "\t\tapst_primary_latency_tol_us, apst_secondary_latency_tol_us;\n};\nusing ControllerEntry = RefEntry;",
    between(apst, "bool NVMeFixPlugin::apstTransitionTime(", "#endif").replace("bool NVMeFixPlugin::", "static bool "),
    "static bool apstAllowed(const RefEntry&) { return true; }",
    "static int refApst(RefEntry& entry, const NVMe::nvme_id_ctrl* ctrl, NVMe::nvme_feat_auto_pst* apstTable,\n"
    "\t\tuint64_t latencyLimitUs, uint64_t minIdleTimeMs) {\n\tint max_ps {-1};\n"
    + fallback(apst, "nvmefix_apst_table(") + "\treturn max_ps;\n}",
    # the plan and descriptors of the host memory buffer
    "constexpr uint64_t HostPage = 4096;",
    "static bool refHmbPlan(const NVMe::nvme_id_ctrl* ctrl, uint64_t maxBytes, nvmefix_hmb_plan& plan) {\n"
    + fallback(hmb, "return nvmefix_hmb_plan_for(") + "}",
    "static bool refHmbDescribe(uint64_t address, uint64_t size, nvmefix_hmb_desc& desc) {\n"
    + fallback(hmb, "return nvmefix_hmb_describe(") + "}",
    # the operational states of registerPowerStates()
    "static unsigned refOperational(const NVMe::nvme_id_ctrl* ctrl, uint8_t* operationalPS) {\n\tunsigned op {};\n"
    + fallback(pm, "nvmefix_operational_states(") + "\tsize_t idx {1};\n"
    + fallback(pm, "entry.operationalPS[idx - 1] = operational[i];").replace("entry.operationalPS", "operationalPS")
    + "\t\tidx++;\n\t}\n\treturn op;\n}",
])

with tempfile.TemporaryDirectory() as tmp:
    work = Path(tmp)
    obj = work / "nvmefix_core.o"
    subprocess.run(["./build-object.sh"], cwd=crate, check=True, env={**__import__("os").environ, "OUT": str(obj)},
                   stdout=subprocess.DEVNULL)
    (work / "reference.inc").write_text(generated)
    binary = work / "core_diff"
    subprocess.run(["clang++", "-std=c++17", "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined",
                    "-Wno-unused-parameter", "-I", str(source), "-I", tmp,
                    str(tests / "core_diff.cpp"), str(obj), "-o", str(binary)], check=True)
    subprocess.run([binary], check=True)
    print("Rust core checks passed")
