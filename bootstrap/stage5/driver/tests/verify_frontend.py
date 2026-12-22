#!/usr/bin/env python3
"""Reject damaged reader builds, then compare an independently rebuilt reader."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def exercise(stage, work, cc, rebuilt):
    app = work / "隔离 工具"
    shutil.copytree(stage, app)
    out = work / "独立 前端"
    temp = work / "scratch"
    temp.mkdir()
    env = dict(PATH="/usr/bin:/bin", HOME=str(work), TMPDIR=str(temp), LC_ALL="C")
    driver = app / "bin/ku-stage5"

    def reject(args, message):
        p = subprocess.run([driver, "build-flow", *args], cwd=work, env=env, capture_output=True,
                           stdin=subprocess.DEVNULL, timeout=25)
        if p.returncode != 1 or p.stdout or message not in p.stderr or any(temp.iterdir()):
            raise ValueError((p.returncode, p.stderr[:400], list(temp.iterdir())))

    reject([], b"requires -o")
    reject(["--root", ".", "-o", out], b"uses installed sources")
    reject(["--producer", driver, "-o", out], b"require build-core")
    out.write_bytes(b"user data")
    reject(["-o", out], b"output already exists")
    if out.read_bytes() != b"user data":
        raise ValueError("overwrote existing output")
    out.unlink()
    for src in ["flow.ku.in", "flow_controls.ku.in", "flow_enums.ku.in",
                "core/bootstrap/stage3/parser.ku", "chain.json"]:
        file = app / "bootstrap/stage5" / src
        saved = file.read_bytes()
        file.write_bytes(saved + b"\n")
        reject(["-o", out], b"changed compiler input")
        file.write_bytes(saved)
        if os.path.lexists(out):
            raise ValueError("partial frontend was published")
    # Only the installed graph scanner and core may participate. A missing
    # earlier flow reader must not prevent the new reader from checking its IR.
    (app / "bin/ku-flow").unlink()
    if rebuilt is None:
        subprocess.run([driver, "build-flow", "--cc", cc, "-o", out], cwd=work, env=env,
                       stdin=subprocess.DEVNULL, timeout=600, check=True)
    else:
        shutil.copyfile(rebuilt, out)
        out.chmod(0o700)
    if any(temp.iterdir()):
        raise ValueError("temporary files left after compilation")
    # No packaged compiler, CLI, source project or native bridge in this directory.
    shutil.rmtree(app)
    path = Path(__file__).resolve().parents[2]
    sys.path.insert(0, str(path))
    import verify_flow04

    current = stage / "bin/ku-flow"
    report = dict(driver=sha256((stage / "bin/ku-stage5").read_bytes()).hexdigest(),
                  rebuilt=sha256(out.read_bytes()).hexdigest(),
                  packaged=sha256(current.read_bytes()).hexdigest())
    report.update(verify_flow04.check_cases(work, out, current))
    report.update(verify_flow04.check_additional(work, out))
    for src in (b"fn main( {", b"fn f(){if(false) return 1 else}", b"enum E{V(a:)}"):
        pair = [verify_flow04.invoke(tool, work, "declared", src) for tool in [out, current]]
        if pair[0] != pair[1] or pair[0][0] != 1 or not pair[0][2]:
            raise ValueError((src, pair))
    report["same_diagnostics"] = 3
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("--cc", default="clang")
    parser.add_argument("--rebuilt", type=Path, help="compare an existing independent build")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ku-independent-flow-") as tmp:
        print(json.dumps(exercise(args.stage.resolve(), Path(tmp).resolve(), args.cc, args.rebuilt), indent=2))
