"""Run the ASPM L1.2 register sequence against simulated root port and SSD configuration spaces: the C++ of
pcie_l1ss.hpp, then NVMeFixCoreRust (needs cargo on PATH)."""
from pathlib import Path
import os
import subprocess
import tempfile

tests = Path(__file__).resolve().parent
source = tests.parent / "NVMeFix"
crate = tests.parent / "NVMeFixCoreRust"

with tempfile.TemporaryDirectory() as tmp:
    obj = Path(tmp) / "nvmefix_core.o"
    subprocess.run(["./build-object.sh"], cwd=crate, check=True, env={**os.environ, "OUT": str(obj)},
                   stdout=subprocess.DEVNULL)
    for name, extra in (("C++", []), ("Rust", ["-include", str(tests / "l1ss_rust.hpp"), str(obj)])):
        binary = Path(tmp) / "l1ss"
        subprocess.run(["clang++", "-std=c++14", "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined",
                        "-I", str(source), *extra[:2], str(tests / "l1ss.cpp"), *extra[2:], "-o", str(binary)],
                       check=True)
        subprocess.run([binary], check=True)
        print(f"ASPM L1.2 checks passed ({name})")
