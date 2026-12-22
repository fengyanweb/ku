#!/usr/bin/env python3
"""Exercise real command-line arguments through the installed native Stage5 compiler."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def run(argv, cwd, expected=0, **options):
    proc = subprocess.run(argv, cwd=cwd, capture_output=True, timeout=90, **options)
    if proc.returncode != expected or (not expected and proc.stderr):
        raise ValueError(f"{argv[:3]}: exit={proc.returncode} stderr={proc.stderr[:500]!r}")
    return proc


def exercise(binary, directory):
    for args in [[], [""], ["甲 🙂", "a b", "--", "--help", "x\ny", "a$(touch injected)"]]:
        expected = f"{len(args)}\n{len(args)}\n".encode()
        if args:
            expected += (args[0] + "\n").encode()
        if run([binary, *args], directory).stdout != expected:
            raise ValueError("lost argument boundaries or included the process name")
    result = run([binary, b"first", b"\xff"], directory, expected=1)
    if result.stderr != b"program argument is not valid UTF-8\n" or result.stdout:
        raise ValueError("invalid process arguments were not rejected")
    if (directory / "injected").exists():
        raise ValueError("unexpected shell evaluation")


def verify(stage, directory, cc):
    launcher = stage / "bin/ku-stage5"
    source = directory / "main.ku"
    helper = directory / "helper.ku"
    source.write_text('''import { Read } from "./helper.ku"
fn main(): null! {
    a = Read()?
    b = Read()?
    println(a.len())
    println(b.len())
    if (a.len() > 0) { println(a[0]) }
    return ok(null)
}
''', encoding="utf-8")
    helper.write_text('''import "std.cli"
fn Read(): [str]! {
    args = cli.args()?
    return ok(args)
}
''', encoding="utf-8")
    run([launcher, "check", source], directory)
    executable = directory / "命令 行"
    run([launcher, "build", source, "--cc", cc, "-o", executable], directory)
    exercise(executable, directory)
    out = directory / "portable"
    run([launcher, "emit-c", source, "-o", out], directory)
    plan = json.loads((out / "link-plan.json").read_bytes())
    builtins = [p["unit"] for p in plan["providers"] if "builtin" in p["unit"]]
    if builtins != [{"builtin": ["std/cli.ku", 8], "symbol": "KuBootstrapCliArgs"}]:
        raise ValueError(f"unexpected cli link provider {builtins}")
    sanitized = directory / "sanitized"
    run([cc, "-std=c11", "-O2", "-pedantic-errors", "-Wall", "-Wextra", "-Werror",
         "-fsanitize=address,undefined", "-fno-sanitize-recover=all", "-I", out / "include",
         *sorted(out.glob("provider-*/unit.c")), "-o", sanitized], directory)
    exercise(sanitized, directory)
    for body, diagnostic in [
        ('import "std.cli"\nfn main(): null! { a = cli.args(1)?; println(a.len()); return ok(null) }\n',
         b"linked_dependency_arity"),
        ('import "std.fs"\nfn main(): null! { a = fs.args()?; println(a.len()); return ok(null) }\n',
         b"undefined_linked_dependency"),
        ('import "std.cli"\nfn main(): null! { cli = 1; a = cli.args()?; println(a.len()); return ok(null) }\n',
         b"shadowed_linked_dependency"),
    ]:
        source.write_text(body, encoding="utf-8")
        result = run([launcher, "check", source], directory, expected=1)
        if diagnostic not in result.stderr:
            raise ValueError(f"expected {diagnostic}, got {result.stderr[:300]!r}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("install", type=Path)
    parser.add_argument("--cc", default=os.environ.get("CC", "clang"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ku-cli-") as tmp:
        verify(args.install.resolve(strict=True), Path(tmp).resolve(), args.cc)
    print("native cli.args: startup, repeated ownership, diagnostics and portable ASan/UBSan passed")
