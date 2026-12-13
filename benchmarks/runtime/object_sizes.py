#!/usr/bin/env python3
"""Compare Cortex-M object sizes from saved runtime benchmarks without linking."""
import argparse
import hashlib
import json
from pathlib import Path

import run as benchmark


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path, nargs="+", help="results.json files from run.py")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    flags = ["-std=c11", "-mthumb", "-ffunction-sections", "-fdata-sections"]
    data = {
        "cc_version": benchmark.run(["arm-none-eabi-gcc", "--version"]).splitlines()[0],
        "common_flags": flags,
        "object_files_only": True,
        "builds": [],
    }
    for path in args.results:
        record = json.loads(path.read_text())
        build = {"compiler": record["compiler_version"], "core_opt": record.get("core_opt"),
                 "heap_bytes": record["heap_bytes"], "objects": []}
        for item in record["cases"]:
            name, opt = item["name"], item["optimization"]
            folder = path.parent / "build" / name
            source = folder / "generated/emela_embedded.c"
            if hashlib.sha256(source.read_bytes()).hexdigest() != item["generated_c_sha256"]:
                raise RuntimeError(f"saved generated C differs: {source}")
            for cpu in ["cortex-m0plus", "cortex-m4"]:
                obj = folder / f"{cpu}-{opt}.o"
                benchmark.run(["arm-none-eabi-gcc", *flags, f"-mcpu={cpu}", f"-{opt}",
                               "-c", source, "-o", obj])
                sizes = benchmark.run(["arm-none-eabi-size", obj]).splitlines()[1].split()
                text, initialized, bss = map(int, sizes[:3])
                build["objects"].append({"name": name, "cpu": cpu, "optimization": opt,
                                         "text": text, "data": initialized, "bss": bss})
        data["builds"].append(build)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(data, indent=2) + "\n")


if __name__ == "__main__":
    main()
