#!/usr/bin/env python3
"""Check stage5 fs.write and fs.mkdir lowering without running user programs."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


FS = 'import { fs } from "std"'
CASES = (
    ("valid", FS, 'fs.mkdir("out")? fs.write("out/a", "ok")?', ""),
    ("wrong-type", FS, 'fs.write("a", 1)?', "linked_argument_type"),
    ("wrong-arity", FS, "fs.mkdir()?", "linked_dependency_arity"),
    ("missing-try", FS, 'fs.write("a", "b")', "unsupported_linked_try"),
    ("unbound", "", 'fs.mkdir("out")?', "undefined_linked_dependency"),
    ("local", FS, 'fs = "x" fs.mkdir("out")?', "shadowed_linked_dependency"),
    ("other", 'import fs from "./other.ku"', 'fs.write("a", "b")?', "missing_export"),
    ("collision", FS, 'fs.mkdir("out")?', "linked_builtin_collision"),
)


def snapshot(root):
    return {
        path.relative_to(root): path.read_bytes() if path.is_file() else None
        for path in root.rglob("*")
    }


def exercise(compiler, root, case, imports, body, diagnostic):
    caller = root / "caller"
    project = root / "project"
    caller.mkdir()
    project.mkdir()
    main = project / "main.ku"
    main.write_text(
        f"{imports}\nfn main(): null! {{\n    {body}\n    return ok(null)\n}}\n",
        encoding="utf-8",
    )
    paths = ["main.ku"]
    if case in ("other", "collision"):
        # A non-std file bound to fs must never resolve to a filesystem call.
        path = "other.ku" if case == "other" else "std/fs.ku"
        provider = project / path
        provider.parent.mkdir(exist_ok=True)
        provider.write_text("fn Other(): int { return 0 }\n", encoding="utf-8")
        paths.append(path)
    manifest = project / "modules.txt"
    manifest.write_text("".join(path + "\n" for path in paths), encoding="utf-8")
    expected = snapshot(root)
    for mode in ("emit-unit-plan", "emit-unit"):
        process = subprocess.run(
            [compiler, mode, manifest, "main"],
            cwd=caller,
            capture_output=True,
            timeout=15,
        )
        if snapshot(root) != expected:
            raise AssertionError(f"{case} {mode} changed the directory during emission")
        if diagnostic:
            marker = f"|{diagnostic}|".encode()
            if process.returncode != 1 or process.stdout or marker not in process.stderr:
                raise AssertionError((case, mode, diagnostic, process))
        elif process.returncode or process.stderr:
            raise AssertionError((case, mode, process))
        elif mode == "emit-unit-plan":
            dependencies = json.loads(process.stdout)["dependencies"]
            symbols = [(dep["source_path"], dep["symbol"]) for dep in dependencies]
            if symbols != [("std/fs.ku", "ku_linked_dep_fs_mkdir"),
                           ("std/fs.ku", "ku_linked_dep_fs_write")]:
                raise AssertionError((mode, symbols))
        elif not all(b"= ku_linked_dep_fs_" + op in process.stdout for op in (b"mkdir(", b"write(")):
            raise AssertionError((mode, process.stdout[:200]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage5", type=Path)
    options = parser.parse_args()
    name = "ku-bootstrap.exe" if os.name == "nt" else "ku-bootstrap"
    compiler = (options.stage5 / "bin" / name).resolve(strict=True)
    for case in CASES:
        with tempfile.TemporaryDirectory(prefix="ku-fs-lowering-") as root:
            exercise(compiler, Path(root), *case)
        print(f"{case[0]}: ok")


if __name__ == "__main__":
    main()
