#!/usr/bin/env python3
"""Compare the release manifest calculator with the actual compiler build."""
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

repo = Path(__file__).resolve().parents[2]
digest = runpy.run_path(str(repo / ".github/scripts/runtime-bundle.py"))["source_digest"]
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    for name in ("Cargo.toml", "Cargo.lock", "build.rs"):
        (root / name).write_text(name)
    before = digest(root)
    support = root / "build_support"
    support.mkdir()
    helper = support / "unicode_tables.rs"
    helper.write_text("first")
    initial = digest(root)
    helper.write_text("other")
    assert len({before, initial, digest(root)}) == 3
    helper.unlink()
    assert digest(root) == before
    ku = Path(sys.argv[1]).resolve(strict=True)
    report = json.loads(subprocess.check_output([ku, "doctor", "--build-identity"], cwd=root, timeout=20))
    assert digest(repo) == report["build_source_sha256"], "CLI and SDK disagree on source inputs"
    print("Build inputs match", report["build_source_sha256"])
