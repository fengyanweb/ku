#!/usr/bin/env python3
"""Bounded native bootstrapping tests. Never launch a full compiler chain."""

from __future__ import annotations

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def exercise(installation, base, cc):
    app = base / "新 入口"
    shutil.copytree(installation, app)
    driver = app / "bin" / "ku-stage5"
    stage = app / "bootstrap/stage5"
    receipt = json.loads((stage / "chain.json").read_bytes())
    scratch = base / "scratch"
    scratch.mkdir()
    env = dict(os.environ, TMPDIR=str(scratch))
    output = base / "protected"

    def run(*extra, failure=None):
        result = subprocess.run([driver, "build-core", "--cc", cc, *extra], cwd=base, env=env,
                                capture_output=True, text=True, timeout=180)
        if failure is None:
            passed = (not result.returncode and not result.stderr and
                      result.stdout == "Strict C11 host and exact BootstrapEntry signature passed\n")
        else:
            passed = result.returncode == 1 and failure in result.stderr
        if not passed or any(scratch.iterdir()) or list(base.glob(".ku-*")):
            raise ValueError(f"build-core {extra}: {result.returncode} {result.stdout[:200]} {result.stderr[:500]}")

    run("--host-check")
    run("--host-check", "-o", output, failure="either --host-check or -o")
    run("--root", base, "-o", output, failure="installed frozen sources")
    sums = app / "sha256.json"
    files = json.loads(sums.read_bytes())
    chain = stage / "chain.json"
    saved = chain.read_bytes()
    for altered, message in (
        (dict(receipt, provider_limit=901), "expected verified stage5"),
        (dict(receipt, comparison=dict(receipt["comparison"], providers=901)), "invalid number"),
        (dict(receipt, c_target="different"), "C target differs"),
    ):
        chain.write_text(json.dumps(altered))
        checksums = {**files, "bootstrap/stage5/chain.json": digest(chain)}
        sums.write_text(json.dumps(checksums))
        run("--host-check", failure=message)
    chain.write_bytes(saved)
    sums.write_text(json.dumps(files))
    output.write_text("keep me")
    run("-o", output, failure="output already exists")
    if output.read_text() != "keep me":
        raise ValueError("overwrote protected output")
    output.unlink()

    producer = base / "prior compiler"
    shutil.copy2(app / "bin/ku-bootstrap", producer)
    identity = {"commit": receipt["source_commit"], "c_target": receipt["c_target"], "sha256": digest(producer)}
    for key in identity:
        (base / "build-identity.json").write_text(json.dumps({**identity, key: "different"}))
        run("--producer", producer, "--host-check", failure="producer identity mismatch")
    noisy = base / "diagnostic"
    noisy.write_text("#!/bin/sh\necho 'producer diagnostic' >&2\nexit 0\n")
    noisy.chmod(0o700)
    (base / "build-identity.json").write_text(json.dumps({**identity, "sha256": digest(noisy)}))
    run("--producer", noisy, "--host-check", failure="producer diagnostic")
    (base / "build-identity.json").write_text(json.dumps(identity))
    host = stage / "core/bootstrap/tools/compiler_driver/host.c"
    saved = host.read_bytes()
    host.write_bytes(saved + b"\n")
    run("--producer", producer, "--host-check", failure="frozen C source mismatch")
    host.write_bytes(saved)

    frozen = stage / "core/bootstrap/tools/compiler_driver/driver.ku"
    saved = frozen.read_bytes()
    frozen.write_bytes(saved + b"\n")
    run("--host-check", failure="frozen module mismatch")
    frozen.write_bytes(saved)

    # A stale golden record for every provider except the real entry makes
    # the next real plan a mandatory failure. No partial ledger may escape.
    index = stage / "provider-sha256.json"
    records = json.loads(index.read_bytes())
    for key in records:
        if not key.startswith("tools/compiler_driver/driver.ku#"):
            records[key][1] = "0" * 64
    index.write_text(json.dumps(records))
    run("--host-check", failure="package hash mismatch")
    files["bootstrap/stage5/provider-sha256.json"] = digest(index)
    sums.write_text(json.dumps(files))
    run("--producer", producer, "-o", output, failure="provider differs from verified stage3 C or plan")
    if os.path.lexists(output):
        raise ValueError("failed generation published an incomplete compiler")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("install", type=Path)
    parser.add_argument("--cc", default=os.environ.get("CC", "clang"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ku-host-check-") as tmp:
        exercise(args.install.resolve(strict=True), Path(tmp).resolve(), args.cc)
    print("build-core: host, producer identity, source and plan validation, cleanup passed")


if __name__ == "__main__":
    main()
