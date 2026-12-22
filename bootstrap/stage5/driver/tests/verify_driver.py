#!/usr/bin/env python3
"""Native Stage5 process, path, publication and signed-provider regressions."""

from __future__ import annotations

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile


def script(path, body):
    path.write_text("#!/bin/sh\nset -eu\n" + body + "\n", encoding="utf-8")
    path.chmod(0o700)


def run(argv, where, env, failure=None):
    result = subprocess.run(argv, cwd=where, env=env, capture_output=True, timeout=90)
    if failure is not None:
        ok = result.returncode in (1, 2) and failure.encode() in result.stderr and not result.stdout
    else:
        ok = not result.returncode and not result.stderr
    if not ok:
        raise ValueError(f"{argv}: status={result.returncode}, stderr={result.stderr[:500]!r}, "
                         f"stdout={result.stdout[:150]!r}")
    return result.stdout


def exercise(install, cwd, compiler, reference):
    stage = install / "bin" / "ku-stage5"
    if stage.read_bytes()[:2] == b"#!":
        raise ValueError("expected native driver")
    scratch = cwd / "临时 $()"
    scratch.mkdir()
    root = cwd / "私有项目"
    root.mkdir()
    entry = root / "入口 $(touch injected).ku"
    model = root / "model.ku"
    model.write_text("""enum Phase { First
    Second }
struct Frame { phase: Phase, line: int }
fn Open(n: int): Frame {
    return Frame { phase: Phase.First, line: n }
}
fn Pass(frame: Frame): Frame! { return ok(frame) }
fn Read(frame: Frame): int {
    phase = frame.phase
    return match phase { Phase.First => frame.line, Phase.Second => 0 }
}
""", encoding="utf-8")
    entry.write_text("""import model from "./model"
fn main(): null! {
    opened = model.Open(43)
    checked = model.Pass(opened)?
    println(model.Read(checked))
    return ok(null)
}
""", encoding="utf-8")
    source = entry.relative_to(cwd)
    env = dict(os.environ, TMPDIR=str(scratch), PATH=str(cwd / "absent-path"))
    normal = dict(os.environ, TMPDIR=str(scratch))
    protected = {path: path.read_bytes() for path in (entry, model)}

    def invoke(action, *extra, fail=None, environ=env, command=stage):
        result = run([command, action, source, "--root", root, *extra], cwd, environ, fail)
        if list(scratch.iterdir()) or list(cwd.glob(".ku-*")):
            raise ValueError(f"{action} left staging files behind")
        if any(path.read_bytes() != data for path, data in protected.items()):
            raise ValueError(f"{action} changed source files")
        return result

    invoke("check")
    plan = json.loads(invoke("ir"))
    if reference:
        original = json.loads(invoke("ir", command=reference / "bin" / "ku-stage5", environ=normal))
        if original != plan:
            raise ValueError("reference link plan, provider digest or structured IR differs")
    emitted = cwd / "C ;$(touch injected)"
    invoke("emit-c", "--output=" + str(emitted))
    if json.loads((emitted / "link-plan.json").read_bytes()) != plan:
        raise ValueError("different ir and emit-c results")
    for i, row in enumerate(plan["providers"]):
        unit = emitted / f"provider-{i:04d}"
        decl = row["unit"]["export"]
        identity = (decl["source_path"] + "\0" + str(decl["node"])).encode()
        expected = "ku_bootstrap_link_" + sha256(identity).hexdigest()
        if (sha256((unit / "emitted.c").read_bytes()).hexdigest() != row["c_sha256"] or
                expected not in (unit / "unit.c").read_text(encoding="utf-8")):
            raise ValueError("provider or canonical symbol digest mismatch")
    invoke("emit-c", "-o", emitted, fail="output already exists")
    invoke("build", fail="require -o")
    invoke("check", "-o", cwd / "unused", fail="require -o")
    dangling = cwd / "dangling"
    dangling.symlink_to(cwd / "missing")
    invoke("build", "-o", dangling, fail="output already exists")
    if not dangling.is_symlink() or dangling.exists():
        raise ValueError("dangling output symlink changed")
    linked = root / "linked.ku"
    linked.symlink_to(entry)
    run([stage, "check", linked], cwd, env, "regular module file")
    run([stage, "check", source, "--root", scratch], cwd, env, "inside the project root")

    # Fail inside a real subprocess and leave a link in its private output.
    # Cleanup must unlink the link itself, never reach the original module.
    broken = cwd / "失败 cc"
    script(broken, 'for arg in "$@"; do last=$arg; done\n'
                   '/bin/ln -s "$SOURCE" "$last"\nexit 73')
    failed = cwd / "failed"
    invoke("build", "--cc", broken, "-o", failed, fail="status 73",
           environ=dict(normal, SOURCE=str(model)))
    if os.path.lexists(failed):
        raise ValueError("failed compiler published an output")

    # A competing writer wins during compilation, after the initial check.
    wrapper = cwd / "cc ;$(touch injected)"
    script(wrapper, 'if [ -n "$RACE" ] && [ ! -e "$RACE" ]; then printf winner >"$RACE"; fi\n'
                    'exec ' + shlex.quote(compiler) + ' "$@"')
    target = cwd / "应用 $(touch injected)"
    invoke("build", "-o", target, "--cc", wrapper, fail="ku-stage5:",
           environ=dict(normal, RACE=str(target)))
    if target.read_bytes() != b"winner":
        raise ValueError("racing output was overwritten")
    program = cwd / "run ;$(touch injected)"
    invoke("build", "-o", program, environ=dict(normal, CC=str(wrapper), RACE=""))
    if run([program], cwd, env) != b"43\n" or (cwd / "injected").exists():
        raise ValueError("incorrect result or shell expansion")

    # Isolate negative tests from the original installation.
    private = cwd / "moved" / "bin"
    shutil.copytree(install / "bin", private)
    launcher = private / "ku-stage5"
    compiler_path = private / "ku-bootstrap"
    compiler_path.rename(private / "real-core")
    original = shlex.quote(str(private / "real-core"))
    script(compiler_path, 'if [ "$1" = emit-unit-plan ]; then\n'
           f'  {original} "$@" | /usr/bin/sed \'s/"schema":/"schema":"duplicate","schema":/\'\n'
           f'else exec {original} "$@"\nfi')
    invoke("check", command=launcher, fail="duplicate JSON field")
    compiler_path.unlink()
    invoke("check", command=launcher, fail="ku-bootstrap")
    (private / "real-core").rename(compiler_path)
    (private / "ku-flow").unlink()
    script(private / "ku-flow", """printf '%s\\n' '{"id":1,"span":[0,0],"args":[1],"regions":[]}'""")
    invalid = cwd / "rejected"
    invoke("emit-c", "-o", invalid, command=launcher, fail="invalid operand")
    if os.path.lexists(invalid):
        raise ValueError("invalid IR published a partial C directory")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("install", type=Path)
    parser.add_argument("--reference", type=Path, help="optional previous installation with the same core")
    parser.add_argument("--cc", default=os.environ.get("CC", "cc"))
    args = parser.parse_args()
    compiler = shutil.which(args.cc)
    if not compiler:
        parser.error("missing C compiler")
    with tempfile.TemporaryDirectory(prefix="ku-driver-") as tmp:
        exercise(args.install.resolve(strict=True), Path(tmp).resolve(), str(Path(compiler).absolute()),
                 args.reference.resolve(strict=True) if args.reference else None)
    print("native driver: paths, argv, ABI, IR, no fallback, cleanup and exclusive publication passed")


if __name__ == "__main__":
    main()
