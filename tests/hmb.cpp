// The production code of nvme_hmb.cpp against a simulated controller and simulated kernel memory.
#include <cassert>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <set>
#include <string>
#include <uuid/uuid.h>

#define DBGLOG(...) ((void)0)
#define SYSLOG(...) ((void)0)
#include "linux_types.h"
#include "nvme.h"
#include "nvmefix_core.h"
namespace Log { static constexpr auto HMB = "hmb"; }

using IOReturn = int;
using UInt32 = uint32_t;
using UInt64 = uint64_t;
constexpr int kIOReturnSuccess = 0, kIOReturnNoResources = 1, kIOReturnNotReady = 2;
constexpr unsigned kIODirectionIn = 1, kIODirectionInOut = 3, kIOMemoryPhysicallyContiguous = 16;
constexpr unsigned kIORegistryIterateRecursively = 1, kIORegistryIterateParents = 2;
constexpr const char* kIOPCITunnelledKey = "IOPCITunnelled";
int plane, *gIOServicePlane = &plane;

// Memory that exists, and the ranges mapped for the SSD
uint64_t liveBytes = 0, largestChunk = UINT64_MAX, freeBytes = UINT64_MAX;
unsigned liveBuffers = 0, liveCommands = 0;
std::map<uint64_t, std::pair<uint64_t, void*>> mapped;
bool failPrepare = false, splitSegments = false;

struct IOBufferMemoryDescriptor {
    void* bytes;
    size_t size;
    static IOBufferMemoryDescriptor* withOptions(unsigned options, size_t size, size_t alignment) {
        assert(alignment == 4096 && size % 4096 == 0 && size);
        if (options & kIOMemoryPhysicallyContiguous && (size > largestChunk || liveBytes + size > freeBytes)) return nullptr;
        auto bytes = aligned_alloc(alignment, size);
        memset(bytes, 0xA5, 4096); // IOKit does not zero it
        liveBytes += size;
        ++liveBuffers;
        return new IOBufferMemoryDescriptor {bytes, size};
    }
    void* getBytesNoCopy() { return bytes; }
    void release() { liveBytes -= size; --liveBuffers; free(bytes); delete this; }
};
struct IOMapper {
    int references = 1;
    void release() { --references; }
    static IOMapper* copyMapperForDevice(void*) { static IOMapper mapper; ++mapper.references; return &mapper; }
};
struct IODMACommand {
    enum MappingOptions { kMapped };
    struct Segment64 { uint64_t fIOVMAddr, fLength; };
    static bool OutputHost64() { return true; }
    IOBufferMemoryDescriptor* memory = nullptr;
    uint64_t address = 0;
    static IODMACommand* withSpecification(bool (*)(), int bits, int, MappingOptions, int, int alignment, IOMapper* mapper) {
        assert(bits == 64 && alignment == 1 && mapper);
        ++liveCommands;
        return new IODMACommand;
    }
    IOReturn setMemoryDescriptor(IOBufferMemoryDescriptor* m, bool autoPrepare) { assert(!autoPrepare); memory = m; return 0; }
    IOReturn clearMemoryDescriptor(bool) { assert(!address); memory = nullptr; return 0; }
    IOReturn prepare(uint64_t offset, uint64_t size) {
        assert(!offset && size == memory->size);
        if (failPrepare) return kIOReturnNoResources;
        static uint64_t next = 0x1'0000'0000;
        address = next;
        next += size + 4096;
        mapped[address] = {size, memory->bytes};
        return 0;
    }
    IOReturn complete() { assert(address); mapped.erase(address); address = 0; return 0; }
    IOReturn genIOVMSegments(UInt64* offset, void* segments, UInt32* count) {
        assert(!*offset && *count == 1);
        *static_cast<Segment64*>(segments) = {address, splitSegments ? 4096 : memory->size};
        return 0;
    }
    void release() { assert(!memory); --liveCommands; delete this; }
};
#define kIODMACommandOutputHost64 (IODMACommand::OutputHost64)

struct IOMemoryMap {
    uint32_t* registers;
    size_t getLength() { return 0x1000; }
    uintptr_t getVirtualAddress() { return reinterpret_cast<uintptr_t>(registers); }
    void release() { delete this; }
};
struct IOPCIDevice {
    alignas(8) uint32_t registers[0x1000 / 4] {};
    bool tunnelled = false;
    const void* metaCast(const char*) const { return this; }
    void* metaCast(const char*) { return this; }
    void* getProperty(const char* key, int*, unsigned options) {
        assert(!strcmp(key, kIOPCITunnelledKey) && options == 3);
        return tunnelled ? this : nullptr;
    }
    IOMemoryMap* mapDeviceMemoryWithIndex(int index) { assert(!index); return new IOMemoryMap {registers}; }
};
struct IOService {
    IOPCIDevice pci;
    std::string status;
    uint64_t size = 0;
    // the controller's feature
    bool enabled = false, rejectSet = false, rejectGet = false, ignoreSet = false;
    unsigned sets = 0, gets = 0;
    uint32_t dwords[4] {};
    IOPCIDevice* getParentEntry(int*) { return &pci; }
    void setProperty(const char* key, const char* value) { assert(!strcmp(key, "nvmef-hmb-status")); status = value; }
    void setProperty(const char* key, uint64_t value, int) { assert(!strcmp(key, "nvmef-hmb-size")); size = value; }
};
bool noHMB = false;
bool checkKernelArgument(const char* name) { assert(!strcmp(name, "-nvmefnohmb")); return noHMB; }
uint64_t maxMBProperty = UINT64_MAX;
void propertyFromParent(IOService*, const char* name, uint64_t& value) {
    assert(!strcmp(name, "nvme-hmb-max-mb"));
    if (maxMBProperty != UINT64_MAX) value = maxMBProperty;
}

struct NVMeFixPlugin {
    static constexpr uint64_t defaultHostMemoryMB {128};
    struct HostMemory;
    struct ControllerEntry { IOService* controller; HostMemory* hostMemory = nullptr; };
    void setupHMB(ControllerEntry&, const NVMe::nvme_id_ctrl*);
    void enableHMB(ControllerEntry&);
    IOReturn HMBenabled(ControllerEntry&, bool&);
    IOReturn NVMeFeatures(ControllerEntry& entry, unsigned fid, unsigned* word, IOBufferMemoryDescriptor* buffer,
                          uint32_t* result, bool set, const uint32_t* dwords = nullptr) {
        auto& ssd = *entry.controller;
        assert(fid == NVMe::NVME_FEAT_HOST_MEM_BUF);
        if (!set) {
            // The attributes are written to the buffer.
            assert(buffer && buffer->size == 4096 && !dwords);
            ++ssd.gets;
            if (ssd.rejectGet) return kIOReturnNoResources;
            memset(buffer->getBytesNoCopy(), 0xFF, 4096);
            *result = ssd.enabled | 0xF0;
            return 0;
        }
        assert(!buffer && dwords && *word == NVMe::NVME_HOST_MEM_ENABLE); // never Memory Return
        assert(!ssd.enabled); // a second enable is a Command Sequence Error
        ++ssd.sets;
        if (ssd.rejectSet) return kIOReturnNoResources;
        memcpy(ssd.dwords, dwords, sizeof(ssd.dwords));
        ssd.enabled = !ssd.ignoreSet;
        use(ssd);
        return 0;
    }
    // What the SSD does with the buffer: follow the descriptors and write to all of it
    static void use(IOService& ssd) {
        uint64_t list = ssd.dwords[1] | uint64_t(ssd.dwords[2]) << 32, pages = 0;
        assert(mapped.count(list) && ssd.dwords[3] && ssd.dwords[3] * sizeof(NVMe::nvme_host_mem_buf_desc) <= mapped[list].first);
        auto descs = static_cast<NVMe::nvme_host_mem_buf_desc*>(mapped[list].second);
        std::set<uint64_t> seen {list};
        for (uint32_t i = 0; i < ssd.dwords[3]; ++i) {
            assert(!descs[i].rsvd && seen.insert(descs[i].addr).second && mapped.count(descs[i].addr));
            auto& range = mapped[descs[i].addr];
            assert(range.first == uint64_t(descs[i].size) * 4096);
            memset(range.second, 0x5A, range.first);
            pages += descs[i].size;
        }
        assert(pages == ssd.dwords[0]);
    }
};
#include "hmb.inc"

struct SSD : IOService {
    NVMeFixPlugin plugin;
    NVMeFixPlugin::ControllerEntry entry {this};
    NVMe::nvme_id_ctrl* id = static_cast<NVMe::nvme_id_ctrl*>(calloc(1, sizeof(NVMe::nvme_id_ctrl)));
    uint64_t before = liveBytes;
    unsigned buffers = liveBuffers, commands = liveCommands;
    SSD() {
        id->hmpre = 16384; // 64 MiB
        id->hmmin = 2048;  // 8 MiB
        pci.registers[NVMe::NVME_REG_CC / 4] = NVMe::NVME_CC_ENABLE;
    }
    ~SSD() { free(id); }
    void setup() { plugin.setupHMB(entry, id); }
    void wake() { plugin.enableHMB(entry); }
    bool clean() { return !entry.hostMemory && liveBytes == before && liveBuffers == buffers && liveCommands == commands; }
    uint64_t MiB() { return (uint64_t(dwords[0]) * 4096) >> 20; }
};

int main() {
    {
        SSD ssd;
        ssd.setup();
        assert(ssd.enabled && ssd.status == "enabled" && ssd.size == 64 << 20 && ssd.MiB() == 64 && ssd.dwords[3] == 16);
        ssd.setup(); // a second setup changes nothing
        ssd.wake();  // still enabled after a transition without a reset
        assert(ssd.sets == 1);
        // a reset turned it off: the same memory is enabled again
        uint32_t first[4];
        memcpy(first, ssd.dwords, sizeof(first));
        auto bytes = liveBytes;
        ssd.enabled = false;
        ssd.wake();
        assert(ssd.enabled && ssd.sets == 2 && !memcmp(first, ssd.dwords, sizeof(first)) && liveBytes == bytes);
        // not while the controller is off or gone; the memory stays
        ssd.enabled = false;
        ssd.pci.registers[NVMe::NVME_REG_CC / 4] = UINT32_MAX;
        ssd.wake();
        assert(!ssd.enabled && ssd.sets == 2 && ssd.status == "failed" && !ssd.size && liveBytes == bytes);
    }
    {
        SSD ssd; // failed commands: the SSD may still use the memory, and a later wake tries again
        ssd.rejectSet = true;
        ssd.setup();
        assert(!ssd.enabled && ssd.status == "failed" && ssd.entry.hostMemory && liveBytes > ssd.before);
        ssd.rejectSet = false;
        ssd.wake();
        assert(ssd.enabled && ssd.status == "enabled");
    }
    {
        SSD ssd; // accepted, but not enabled
        ssd.ignoreSet = true;
        ssd.setup();
        assert(ssd.status == "failed" && ssd.entry.hostMemory);
    }
    // Everything that leaves the buffer off sends no command and keeps no memory
    { SSD ssd; ssd.id->hmpre = 0; ssd.setup(); assert(ssd.clean() && !ssd.gets && !ssd.sets && ssd.status.empty()); }
    { SSD ssd; noHMB = true; ssd.setup(); noHMB = false; assert(ssd.clean() && !ssd.gets && ssd.status == "off"); }
    { SSD ssd; maxMBProperty = 0; ssd.setup(); assert(ssd.clean() && !ssd.gets && ssd.status == "off"); }
    { SSD ssd; maxMBProperty = 4; ssd.setup(); assert(ssd.clean() && !ssd.gets); }
    { SSD ssd; maxMBProperty = 32; ssd.setup(); maxMBProperty = UINT64_MAX; assert(ssd.enabled && ssd.MiB() == 32); }
    { SSD ssd; ssd.pci.tunnelled = true; ssd.setup(); assert(ssd.clean() && !ssd.gets && ssd.status == "off: external SSD"); }
    { SSD ssd; ssd.enabled = true; ssd.setup(); assert(ssd.clean() && !ssd.sets && ssd.enabled); }
    { SSD ssd; ssd.rejectGet = true; ssd.setup(); assert(ssd.clean() && !ssd.sets); }
    for (uint32_t cc : {0u, UINT32_MAX, NVMe::NVME_CC_ENABLE | 1u << NVMe::NVME_CC_MPS_SHIFT}) {
        SSD ssd; // disabled, gone, 8 KiB pages
        ssd.pci.registers[NVMe::NVME_REG_CC / 4] = cc;
        ssd.setup();
        assert(ssd.clean() && !ssd.sets);
    }
    { SSD ssd; failPrepare = true; ssd.setup(); failPrepare = false; assert(ssd.clean() && !ssd.sets); }
    { SSD ssd; splitSegments = true; ssd.setup(); splitSegments = false; assert(ssd.clean() && !ssd.sets); }
    {
        SSD ssd; // fragmented memory: 1 MiB chunks
        largestChunk = 1 << 20;
        ssd.setup();
        assert(ssd.enabled && ssd.MiB() == 64 && ssd.dwords[3] == 64);
        largestChunk = UINT64_MAX;
    }
    {
        SSD ssd; // little memory: any amount from the minimum on is used
        freeBytes = liveBytes + (20 << 20);
        ssd.setup();
        assert(ssd.enabled && ssd.MiB() >= 8 && ssd.MiB() < 20);
        SSD other; // below the minimum
        freeBytes = liveBytes + (7 << 20);
        other.setup();
        assert(other.clean() && !other.sets);
        freeBytes = UINT64_MAX;
    }
    {
        SSD ssd; // few descriptors
        ssd.id->hmmaxd = 3;
        ssd.setup();
        assert(ssd.enabled && ssd.MiB() == 64 && ssd.dwords[3] <= 3);
    }
    {
        SSD ssd; // a buffer that is no multiple of the chunk size
        ssd.id->hmpre = 16384 + 100;
        ssd.setup();
        assert(ssd.enabled && ssd.dwords[0] == 16384 + 100);
    }
}
