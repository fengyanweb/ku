#!/usr/bin/env python3
"""Read-only comparison of a native build-core output and a verified Stage3 generation."""

from __future__ import annotations

import argparse
from hashlib import sha256
import json
from pathlib import Path


def digest(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"expected regular file {path}")
    value = sha256()
    with path.open("rb") as stream:
        while block := stream.read(65536):
            value.update(block)
    return value.hexdigest()


def unique(items):
    result = {}
    for key, value in items:
        if key in result:
            raise ValueError(f"duplicate field {key}")
        result[key] = value
    return result


def read(path):
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def compare(install, output, reference, producer):
    stage = install / "bootstrap/stage5"
    receipt = read(stage / "chain.json")
    target = receipt["stage3"]
    if digest(reference) != target["ledger_sha256"]:
        raise ValueError("reference ledger does not match the installed chain")
    old = read(reference)
    units = output / "units"
    ledger = units / "ledger.json"
    new = read(ledger)
    binary = output / "ku-bootstrap"
    identity = read(output / "build-identity.json")
    expected = dict(commit=receipt["source_commit"], sha256=digest(binary),
                    producer_sha256=digest(producer), ledger_sha256=digest(ledger),
                    c_compiler=new["c_compiler"], c_target=receipt["c_target"])
    if identity != expected:
        raise ValueError("incorrect generation identity")
    for key in ("entry", "source_commit", "producer_source_commit", "mode", "limit", "attempted",
                "unresolved", "builtins", "c_flags", "c_target", "linked"):
        if new[key] != old[key]:
            raise ValueError(f"ledger mismatch in {key}")
    rows = new["providers"]
    if (new["unresolved"] or new["producer_sha256"] != identity["producer_sha256"] or
            not 1 <= len(rows) == len(old["providers"]) == new["attempted"] <= 900):
        raise ValueError("invalid producer or incomplete provider set")
    for i, (actual, baseline) in enumerate(zip(rows, old["providers"]), 1):
        if actual != baseline:
            keys = [k for k in actual.keys() | baseline.keys() if actual.get(k) != baseline.get(k)]
            raise ValueError(f"provider {i} {baseline['key']} differs in {sorted(keys)}")
        for kind, extension in (("c", ".c"), ("plan", ".plan.json")):
            name = f"{i:03d}{extension}"
            if actual[kind] != name or digest(units / name) != baseline[f"{kind}_sha256"]:
                raise ValueError(f"provider {name} differs from verified ledger")
    print(f"Exact match of {len(rows)} providers, manifests, plans, C and object digests")
    if identity["sha256"] != target["sha256"]:
        raise ValueError(f"whole compiler differs: {identity['sha256']} vs {target['sha256']}")
    print(f"Whole compiler SHA-256 matches Stage3: {identity['sha256']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("install", type=Path)
    parser.add_argument("output", type=Path, help="directory produced by ku-stage5 build-core -o")
    parser.add_argument("reference", type=Path, help="Stage3 units/ledger.json")
    parser.add_argument("--producer", type=Path)
    args = parser.parse_args()
    compare(args.install, args.output, args.reference, args.producer or args.install / "bin/ku-bootstrap")


if __name__ == "__main__":
    main()
