"""Regenerate the test-only owned programs from the fixed v0.27.0 checkout."""

import argparse
import gzip
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
BASE = "9a418ec7d7e11c766216702453390e821c933540"


def project(record):
    """Translate only the changed fields. The saved-input envelope is never involved."""
    if "key" in record and "body" in record:
        record["keys"] = [record.pop("key")]
    if "ev" in record and "sets" in record:
        record["uses"] = record["ev"]
    if isinstance(record.get("Scope"), dict):
        record["Scope"]["background"] = False
    if "label_of" in record:
        record["display"] = None
    return record


def capture(root):
    archive = root / "base.tar"
    subprocess.run(["git", "archive", "-o", archive, BASE], cwd=HERE.parents[4], check=True)
    subprocess.run(["tar", "xf", archive], cwd=root, check=True)
    crate = root / "crates/emelino-cli"
    examples = crate / "examples"
    examples.mkdir(exist_ok=True)
    shutil.copy(HERE / "capture.rs", examples)
    sources = []
    for key in json.loads((HERE / "retired.json").read_text()):
        path = crate / "tests/compat/legacy-corpus/sources" / f"{key}.emel"
        if hashlib.sha256(path.read_bytes()).hexdigest() != key:
            raise ValueError(f"Unexpected frozen source for {key}")
        sources.append(path)
    command = ["cargo", "run", "--locked", "-p", "emelino-cli", "--example", "capture", "--"]
    result = subprocess.check_output([*command, *sources], cwd=root)
    data = dict(json.loads(line, object_hook=project) for line in result.splitlines())
    if len(data) != len(sources):
        raise ValueError("Missing or duplicate program")
    return json.dumps(data, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="Replace the checked-in fixture")
    args = parser.parse_args()
    destination = HERE / "retired.json.gz"
    with tempfile.TemporaryDirectory() as temp:
        content = capture(Path(temp))
    if args.write:
        with gzip.GzipFile(destination, mode="wb", mtime=0) as stream:
            stream.write(content)
    elif gzip.decompress(destination.read_bytes()) != content:
        raise SystemExit("Archived programs differ from the v0.27.0 projection")
    print("Verified the retired programs against " + BASE)


if __name__ == "__main__":
    main()
