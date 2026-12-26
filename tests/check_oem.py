"""Run the OEM name lookup of nvme_quirks.cpp against fake device tree, NVRAM and EFI variables."""
from pathlib import Path
import subprocess
import tempfile

source = (Path(__file__).resolve().parents[1] / "NVMeFix/nvme_quirks.cpp").read_text()
start = source.index("static nvme_quirks check_vendor_combination_bug(")
body = source[start:source.index("#if defined(NVMEFIX_RUST)", start)]

mock = r"""
#include <algorithm>
#include <cassert>
#include <cstdint>
#include <cstring>
#include <map>
#include <string>
#define DBGLOG(...) ((void)0)
#define LILU_VENDOR_GUID "guid"
#define NVRAM_PREFIX(x, y) x ":" y
using std::size_t;
template <class A, class B> size_t min(A a, B b) { return std::min<size_t>(a, b); }
using nvme_quirks = int;
constexpr int NVME_QUIRK_NONE = 0;
struct OSData {
    std::string bytes;
    size_t getLength() const { return bytes.size(); }
    const void* getBytesNoCopy() const { return bytes.data(); }
};
#define OSDynamicCast(type, value) (value)
std::map<std::string, OSData> iodt, nvram, efi;
void* gIODTPlane;
struct IORegistryEntry {
    OSData* getProperty(const char* name) { return iodt.count(name) ? &iodt[name] : nullptr; }
    void release() {}
    static IORegistryEntry* fromPath(const char*, void*) { static IORegistryEntry e; return iodt.empty() ? nullptr : &e; }
};
void lilu_os_memcpy(void* d, const void* s, size_t n) { memcpy(d, s, n); }
struct Buffer { static void deleter(uint8_t* p) { delete[] p; } };
struct NVStorage {
    enum { OptAuto = 0, OptRaw = 1 };
    bool init() { return true; }
    void deinit() {}
    uint8_t* read(const char* key, uint32_t& size, uint8_t opts = OptAuto) {
        if (opts != OptRaw || !nvram.count(key)) return nullptr; // OpenCore's strings have no Lilu header
        auto& v = nvram[key].bytes;
        size = v.size();
        auto p = new uint8_t[size];
        memcpy(p, v.data(), size);
        return p;
    }
};
constexpr int EFI_SUCCESS = 0;
struct EfiRuntimeServices {
    static inline int LiluVendorGuid;
    static inline bool locked;
    static EfiRuntimeServices* get(bool lock = false) {
        static EfiRuntimeServices s;
        assert(!locked);
        locked = lock;
        return &s;
    }
    void put() { assert(locked); locked = false; }
    int getVariable(const char16_t* name, void*, uint32_t*, uint64_t* size, void* out) {
        assert(locked); // other plugins call EFI too
        std::string key;
        while (*name) key += static_cast<char>(*name++);
        if (!efi.count(key)) return 1;
        *size = std::min<uint64_t>(*size, efi[key].bytes.size());
        memcpy(out, efi[key].bytes.data(), *size);
        return EFI_SUCCESS;
    }
};
std::string gotProduct, gotVendor, gotBoard;
"""
tail = r"""
    gotProduct = foundProduct ? productName : "-";
    gotVendor = foundVendor ? vendorName : "-";
    gotBoard = foundBoard ? boardName : "-";
    if (platform) platform->release();
    return ret;
}
static void expect(const char* p, const char* v, const char* b) {
    check_vendor_combination_bug(0, 0);
    assert(!EfiRuntimeServices::locked);
    assert(gotProduct == p && gotVendor == v && gotBoard == b);
    iodt.clear(); nvram.clear(); efi.clear();
}
int main() {
    // OpenCore: bare strings under the Lilu vendor GUID
    nvram = {{"guid:oem-product", {"XPS 15 9550"}}, {"guid:oem-vendor", {"Dell Inc."}}};
    expect("XPS 15 9550", "Dell Inc.", "-");
    // The device tree wins and is not overwritten by the fallbacks; a missing NUL loses nothing
    iodt = {{"OEMProduct", {std::string("Precision 5510\0", 15)}}, {"OEMVendor", {"Dell Inc."}}};
    nvram = {{"guid:oem-board", {"BOARD"}}, {"guid:oem-vendor", {"other"}}};
    expect("Precision 5510", "Dell Inc.", "BOARD");
    // EFI variables fill what NVRAM lacks
    efi = {{"oem-board", {"PRIME Z370-A"}}};
    expect("-", "-", "PRIME Z370-A");
    // Over-long values are cut inside the buffer
    iodt = {{"OEMBoard", {std::string(200, 'x')}}};
    check_vendor_combination_bug(0, 0);
    assert(gotBoard == std::string(63, 'x'));
}
"""
with tempfile.TemporaryDirectory() as directory:
    binary = Path(directory) / "check"
    subprocess.run(["c++", "-std=c++17", "-fsanitize=address,undefined", "-x", "c++", "-", "-o", str(binary)],
                   input=mock + body + tail, text=True, check=True)
    subprocess.run([binary], check=True)
    print("OEM lookup checks passed")
