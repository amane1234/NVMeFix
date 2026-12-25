"""Run the kext's host memory buffer code against a simulated SSD that uses the memory it is given."""
from pathlib import Path
import os
import subprocess
import tempfile

tests = Path(__file__).resolve().parent
source = tests.parent / "NVMeFix"
hmb = (source / "nvme_hmb.cpp").read_text()

with tempfile.TemporaryDirectory() as tmp:
    work = Path(tmp)
    (work / "hmb.inc").write_text(hmb[hmb.index("struct NVMeFixPlugin::HostMemory {"):])
    obj = work / "nvmefix_core.o"
    subprocess.run(["./build-object.sh"], cwd=tests.parent / "NVMeFixCoreRust", check=True,
                   env={**os.environ, "OUT": str(obj)}, stdout=subprocess.DEVNULL)
    for config, flags, link in (("C++", ["-DNVMEFIX_RUST_NO"], []), ("Rust", [], [str(obj)])):
        binary = work / config
        subprocess.run(["clang++", "-std=c++17", "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined",
                        *flags, "-I", str(source), "-I", tmp, str(tests / "hmb.cpp"), *link, "-o", str(binary)], check=True)
        # The memory an SSD was given is kept on purpose
        subprocess.run([binary], check=True, env={**os.environ, "ASAN_OPTIONS": "detect_leaks=0"})
        print(f"Host memory buffer checks passed ({config})")
