//
// @file nvme_hmb.cpp
//
// NVMeFix
//
// Copyright © 2020 acidanthera. All rights reserved.
//
// This program and the accompanying materials
// are licensed and made available under the terms and conditions of the BSD License
// which accompanies this distribution.  The full text of the license may be found at
// http://opensource.org/licenses/bsd-license.php
// THE PROGRAM IS DISTRIBUTED UNDER THE BSD LICENSE ON AN "AS IS" BASIS,
// WITHOUT WARRANTIES OR REPRESENTATIONS OF ANY KIND, EITHER EXPRESS OR IMPLIED.

// SPDX-License-Identifier: GPL-2.0
/*
 * NVM Express device driver
 * Portions Copyright (c) 2011-2014, Intel Corporation.
 */

#include <IOKit/IODMACommand.h>
#include <IOKit/IOMapper.h>
#include <IOKit/pci/IOPCIDevice.h>

#include "Log.hpp"
#include "NVMeFixPlugin.hpp"
#include "nvmefix_core.h"

/**
 * Host Memory Buffer: SSDs without DRAM may keep their mapping tables in the memory of the host. The SSD
 * reads and writes this memory on its own for as long as it is enabled, therefore:
 *  - It stays allocated and mapped for DMA until reboot once an enable command was sent, whatever the
 *    outcome of the command, and also when the controller goes away.
 *  - A controller reset disables the buffer. It is then enabled again with the same memory, never with
 *    the Memory Return bit: the contents may have changed, e.g. in hibernation.
 */
struct NVMeFixPlugin::HostMemory {
	struct Chunk {
		IOBufferMemoryDescriptor* memory {nullptr};
		IODMACommand* dma {nullptr};
		nvmefix_hmb_desc desc {};

		/* Zeroed, physically contiguous memory in one segment of the SSD's address space */
		bool allocate(uint64_t size, IOMapper* mapper) {
			memory = IOBufferMemoryDescriptor::withOptions(kIODirectionInOut | kIOMemoryPhysicallyContiguous,
														   size, HostPage);
			auto bytes = memory ? memory->getBytesNoCopy() : nullptr;
			if (!bytes) {
				free();
				return false;
			}
			memset(bytes, 0, size);
			dma = IODMACommand::withSpecification(kIODMACommandOutputHost64, 64, 0, IODMACommand::kMapped, 0, 1, mapper);
			if (!dma || dma->setMemoryDescriptor(memory, false) != kIOReturnSuccess) {
				free();
				return false;
			}
			if (dma->prepare(0, size) != kIOReturnSuccess) {
				free();
				return false;
			}
			prepared = true;
			IODMACommand::Segment64 segment {};
			UInt64 offset = 0;
			UInt32 count = 1;
			if (dma->genIOVMSegments(&offset, &segment, &count) != kIOReturnSuccess || count != 1 ||
				segment.fLength != size || !describe(segment.fIOVMAddr, size, desc)) {
				free();
				return false;
			}
			return true;
		}

		/* Only for memory the SSD was never told about */
		void free() {
			if (dma) {
				if (prepared)
					dma->complete();
				dma->clearMemoryDescriptor(false);
				dma->release();
			}
			if (memory)
				memory->release();
			*this = {};
		}

	private:
		bool prepared {false};
	};

	static constexpr uint64_t HostPage {4096};

	Chunk list {}; // The descriptors, read by the SSD
	Chunk* chunks {nullptr};
	uint32_t count {0};
	uint64_t size {0};

	static bool describe(uint64_t address, uint64_t size, nvmefix_hmb_desc& desc);
	static bool plan(const NVMe::nvme_id_ctrl* ctrl, uint64_t maxBytes, nvmefix_hmb_plan& plan);
	bool allocate(const nvmefix_hmb_plan& plan, IOMapper* mapper);
	void freeChunks();
};

/* The descriptor of a range that the SSD may use, false unless it is made of whole pages */
bool NVMeFixPlugin::HostMemory::describe(uint64_t address, uint64_t size, nvmefix_hmb_desc& desc) {
#if defined(NVMEFIX_RUST)
	return nvmefix_hmb_describe(address, size, &desc);
#else
	desc = {};
	if (!address || !size || ((address | size) & (HostPage - 1)) || address + size < address ||
		size / HostPage > UINT32_MAX)
		return false;
	desc.addr = address;
	desc.pages = static_cast<uint32_t>(size / HostPage);
	return true;
#endif
}

/* linux/drivers/nvme/host/pci.c:nvme_setup_host_mem, nvme_alloc_host_mem: what to allocate, false for nothing */
bool NVMeFixPlugin::HostMemory::plan(const NVMe::nvme_id_ctrl* ctrl, uint64_t maxBytes, nvmefix_hmb_plan& plan) {
#if defined(NVMEFIX_RUST)
	return nvmefix_hmb_plan_for(reinterpret_cast<const uint8_t*>(ctrl), sizeof(*ctrl), maxBytes, &plan);
#else
	plan = {};
	constexpr uint64_t chunk {4ull << 20}, smallChunk {64ull << 10}, limit {1ull << 30};
	auto larger = [](uint64_t a, uint64_t b) { return a > b ? a : b; };
	auto smaller = [](uint64_t a, uint64_t b) { return a < b ? a : b; };

	uint64_t preferred = ctrl->hmpre * HostPage, minSize = ctrl->hmmin * HostPage;
	uint64_t minDesc = larger(ctrl->hmminds * HostPage, HostPage);
	uint64_t maxDescs = ctrl->hmmaxd ? smaller(ctrl->hmmaxd, NVMEFIX_HMB_MAX_DESCS) : NVMEFIX_HMB_MAX_DESCS;
	uint64_t max = smaller(maxBytes, limit) & ~(HostPage - 1);
	if (!preferred || minSize > max)
		return false;
	uint64_t size = larger(smaller(preferred, max), minSize);
	if (size < minDesc)
		return false;
	plan.size = size;
	plan.min_size = minSize;
	plan.min_chunk = larger(minDesc, smaller(smallChunk, size));
	// Few descriptors need larger chunks
	uint64_t wanted = larger(larger(chunk, plan.min_chunk), (size + maxDescs - 1) / maxDescs);
	for (plan.max_chunk = 1; plan.max_chunk < wanted;)
		plan.max_chunk <<= 1;
	plan.max_descs = static_cast<uint32_t>(maxDescs);
	return true;
#endif
}

void NVMeFixPlugin::HostMemory::freeChunks() {
	while (count > 0)
		chunks[--count].free();
	size = 0;
}

/* Start with large chunks and halve them until at least the minimum the SSD needs is allocated */
bool NVMeFixPlugin::HostMemory::allocate(const nvmefix_hmb_plan& plan, IOMapper* mapper) {
	constexpr uint64_t listSize {NVMEFIX_HMB_MAX_DESCS * sizeof(nvmefix_hmb_desc)};
	static_assert(listSize % HostPage == 0 && sizeof(nvmefix_hmb_desc) == sizeof(NVMe::nvme_host_mem_buf_desc),
				  "HMB descriptor list");
	if (plan.max_descs > NVMEFIX_HMB_MAX_DESCS)
		return false;
	chunks = new Chunk[plan.max_descs];
	if (!chunks)
		return false;
	if (list.allocate(listSize, mapper)) {
		for (uint64_t chunk = plan.max_chunk; chunk && chunk >= plan.min_chunk; chunk >>= 1) {
			while (count < plan.max_descs && size < plan.size) {
				uint64_t left = plan.size - size, length = left < chunk ? left : chunk;
				// The SSD ignores descriptors below its minimum
				if (length < plan.min_chunk && size)
					break;
				if (!chunks[count].allocate(length, mapper))
					break;
				count++;
				size += length;
			}
			if (size && size >= plan.min_size) {
				auto descs = static_cast<nvmefix_hmb_desc*>(list.memory->getBytesNoCopy());
				for (uint32_t i = 0; i < count; i++)
					descs[i] = chunks[i].desc;
				return true;
			}
			freeChunks();
		}
		list.free();
	}
	delete[] chunks;
	chunks = nullptr;
	return false;
}

/* The SSD, unless it is behind Thunderbolt: such an SSD can go away, and its memory could never be freed */
static IOPCIDevice* builtInSSD(IOService* controller) {
	auto parent = controller->getParentEntry(gIOServicePlane);
	auto pci = parent ? static_cast<IOPCIDevice*>(parent->metaCast("IOPCIDevice")) : nullptr;
	if (!pci || pci->getProperty(kIOPCITunnelledKey, gIOServicePlane, kIORegistryIterateRecursively | kIORegistryIterateParents))
		return nullptr;
	return pci;
}

/* The controller runs with 4096 byte pages, the unit of the sizes it is given */
static bool usesHostPages(IOPCIDevice* pci) {
	auto map = pci->mapDeviceMemoryWithIndex(0);
	if (!map)
		return false;
	bool ok = false;
	if (map->getLength() >= NVMe::NVME_REG_CSTS + sizeof(uint32_t)) {
		auto cc = *reinterpret_cast<volatile uint32_t*>(map->getVirtualAddress() + NVMe::NVME_REG_CC);
		ok = cc != UINT32_MAX && (cc & NVMe::NVME_CC_ENABLE) && !((cc >> NVMe::NVME_CC_MPS_SHIFT) & 0xF);
	}
	map->release();
	return ok;
}

IOReturn NVMeFixPlugin::HMBenabled(ControllerEntry& entry, bool& enabled) {
	// The controller also returns its 4096 byte attributes, which need a buffer.
	auto desc = IOBufferMemoryDescriptor::withOptions(kIODirectionIn, HostMemory::HostPage, HostMemory::HostPage);
	if (!desc)
		return kIOReturnNoResources;
	uint32_t res {};
	auto ret = NVMeFeatures(entry, NVMe::NVME_FEAT_HOST_MEM_BUF, nullptr, desc, &res, false);
	desc->release();
	if (ret == kIOReturnSuccess)
		enabled = (res & NVMe::NVME_HOST_MEM_ENABLE) != 0;
	return ret;
}

/* Allocate the buffer an SSD asks for and enable it. The entry lock is held. */
void NVMeFixPlugin::setupHMB(ControllerEntry& entry, const NVMe::nvme_id_ctrl* ctrl) {
	static_assert(sizeof(nvmefix_hmb_plan) == 40 && sizeof(nvmefix_hmb_desc) == 16 &&
				  offsetof(NVMe::nvme_id_ctrl, hmpre) == 272 && offsetof(NVMe::nvme_id_ctrl, hmmin) == 276 &&
				  offsetof(NVMe::nvme_id_ctrl, hmminds) == 332 && offsetof(NVMe::nvme_id_ctrl, hmmaxd) == 336,
				  "HMB layouts (hmb.rs)");
	if (!ctrl->hmpre || entry.hostMemory)
		return; // An SSD with its own DRAM asks for nothing

	auto skip = [&entry](const char* why) {
		SYSLOG(Log::HMB, "Host memory buffer %s", why);
		entry.controller->setProperty("nvmef-hmb-status", why);
	};
	uint64_t maxMB {defaultHostMemoryMB};
	propertyFromParent(entry.controller, "nvme-hmb-max-mb", maxMB);
	if (checkKernelArgument("-nvmefnohmb") || !maxMB)
		return skip("off");
	auto pci = builtInSSD(entry.controller);
	if (!pci)
		return skip("off: external SSD");

	nvmefix_hmb_plan plan;
	if (!HostMemory::plan(ctrl, maxMB > UINT32_MAX ? UINT64_MAX : maxMB << 20, plan))
		return skip("off: the SSD needs more memory than allowed");
	bool enabled = false;
	if (HMBenabled(entry, enabled) != kIOReturnSuccess)
		return skip("off: failed to read its state");
	if (enabled)
		return skip("already enabled by the system");
	if (!usesHostPages(pci))
		return skip("off: unsupported controller page size");

	auto memory = new HostMemory;
	if (!memory)
		return skip("off: out of memory");
	auto mapper = IOMapper::copyMapperForDevice(pci);
	bool allocated = memory->allocate(plan, mapper);
	if (mapper)
		mapper->release();
	if (!allocated) {
		delete memory;
		return skip("off: out of memory");
	}
	entry.hostMemory = memory; // Never freed from here on, see HostMemory
	enableHMB(entry);
}

/* Enable the buffer unless it still is, at setup and after a transition that may have reset the controller */
void NVMeFixPlugin::enableHMB(ControllerEntry& entry) {
	auto memory = entry.hostMemory;
	if (!memory)
		return;
	bool enabled = false;
	auto ret = HMBenabled(entry, enabled);
	if (ret == kIOReturnSuccess && enabled)
		return;
	if (ret == kIOReturnSuccess) {
		auto pci = builtInSSD(entry.controller);
		if (!pci || !usesHostPages(pci)) {
			ret = kIOReturnNotReady;
		} else {
			unsigned dword11 = NVMe::NVME_HOST_MEM_ENABLE;
			const uint32_t dwords[4] {
				static_cast<uint32_t>(memory->size / HostMemory::HostPage),
				static_cast<uint32_t>(memory->list.desc.addr),
				static_cast<uint32_t>(memory->list.desc.addr >> 32),
				memory->count
			};
			ret = NVMeFeatures(entry, NVMe::NVME_FEAT_HOST_MEM_BUF, &dword11, nullptr, nullptr, true, dwords);
			if (ret == kIOReturnSuccess)
				ret = HMBenabled(entry, enabled);
		}
	}
	bool ok = ret == kIOReturnSuccess && enabled;
	if (ok)
		DBGLOG(Log::HMB, "Enabled %u MiB in %u chunks", static_cast<uint32_t>(memory->size >> 20), memory->count);
	else
		SYSLOG(Log::HMB, "Failed to enable the host memory buffer with 0x%x", ret);
	entry.controller->setProperty("nvmef-hmb-status", ok ? "enabled" : "failed");
	entry.controller->setProperty("nvmef-hmb-size", ok ? memory->size : 0, 64);
}
