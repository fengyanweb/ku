"""Verify the launcher's native descriptor writer against the original Stage 0 encoder."""
from argparse import ArgumentParser
import json
from pathlib import Path
import re
import shutil
import subprocess
from tempfile import TemporaryDirectory


SRC = Path(__file__).resolve().parents[1] / "src"
MODULE = SRC / "interop_record.ku"
BEFORE = '''fn writeBinding(&base: str, &sig: NativeSignature, &header: str, &digest: str): null! {
    text = json.encode({api:sig.name.clone(),target:sig.target.clone(),release:sig.release.clone(),
        result:sig.result.clone(),params:sig.args.clone(),address:sig.address,length:sig.length,
        header:header.clone(),sha256:digest.clone()})?
    return fs.write_new(base.clone()+"-"+sig.name.clone()+".json",text)
}
'''
# Include control characters that cannot be passed in argv, plus a checked
# failure after a valid prefix but before write_new is entered.
APP = r'''fn main():null! {
    args = cli.args()?
    controls = LinkPlanJsonControls()?
    digest = "abc123"
    if (args.len() == 2) {
        i = 0
        while (i < 18) {
            digest += digest.clone()
            i = i + 1
        }
    }
    header = "头 文件/abi\\name.h"
    file = "binding"
    sig = NativeSignature { name:"Probe", target:"r\"x", release:controls, result:"const char *",
        args:args, address:0 - 1, length:0 }
    writeBinding(file,sig,header,digest)?
    println(sig.name)
    println(sig.args.len())
    println(sig.release.byte_len())
    return ok(null)
}
'''


def invoke(cwd, *argv, code=0):
    p = subprocess.run(argv, cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
    if p.returncode != code or (p.stderr and not code) or (code and not p.stderr):
        raise ValueError((argv[:3], p.returncode, p.stderr[:350]))
    if b'Sanitizer' in p.stderr or b'runtime error:' in p.stderr:
        raise ValueError((argv[:3], p.stderr[:500]))
    return p.stdout, p.stderr


def excerpt(path, start):
    text = path.read_text(encoding="utf-8")
    left = text.index(start)
    return text[left:text.index("\n}\n", left)+3]


def providers(root, stage):
    shutil.copyfile(MODULE, root / MODULE.name)
    modules = root / "modules.txt"
    modules.write_bytes((MODULE.name + "\n").encode())
    compiler = stage / "bin/ku-bootstrap"
    symbols = re.findall(r"^fn (\w+)\(", MODULE.read_text(encoding="utf-8"), re.M)
    if "BindingRecord" not in symbols:
        raise ValueError("missing encoder")
    for name in symbols:
        plan, _ = invoke(root, compiler, "emit-unit-plan", modules.name, name)
        declaration = json.loads(plan)["export"]
        code, _ = invoke(root, compiler, "emit-unit", modules.name, name)
        if declaration["source_name"] != name or declaration["symbol"].encode() + b"(" not in code:
            raise ValueError((name, "provider identity"))
        print("provider", name, flush=True)


def build(root, stage, ku, cc, reference):
    project = root / ("old" if reference else "new")
    source = project / "src"
    source.mkdir(parents=True)
    binary = project / "bin/app"
    binary.parent.mkdir()
    app = source / "main.ku"
    # Exercise the actual descriptor and call site without building or
    # invoking any native library, package manager or header inspector.
    signature = excerpt(SRC / "interop_types.ku", "struct NativeSignature {")
    text = 'import { fs, cli, json } from "std"\n' if reference else 'import { fs, cli } from "std"\n'
    if reference:
        text += excerpt(MODULE, "fn LinkPlanJsonControls(") + signature + BEFORE
    else:
        text += 'import { BindingRecord, LinkPlanJsonControls } from "./interop_record.ku"\n'
        shutil.copyfile(MODULE, source / MODULE.name)
        text += signature + excerpt(SRC / "interop.ku", "fn writeBinding(")
    app.write_text(text + APP, encoding="utf-8")
    if reference:
        invoke(project, ku, "build", app, "--offline", "--release", "-o", binary)
        return [binary]
    tool = stage / "bin/ku-stage5"
    invoke(project, tool, "check", app, "--root", project)
    invoke(project, tool, "build", app, "--root", project, "--cc", cc, "-o", binary)
    emitted = project / "portable"
    invoke(project, tool, "emit-c", app, "--root", project, "-o", emitted)
    sanitized = binary.parent / "sanitized"
    invoke(project, cc, "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-pedantic-errors",
           "-D_POSIX_C_SOURCE=200809L", "-D_XOPEN_SOURCE=700", "-fsanitize=address,undefined",
           "-fno-sanitize-recover=all", "-I", emitted / "include",
           *sorted(emitted.glob("provider-*/unit.c")), "-o", sanitized)
    return [binary, sanitized]


def exercise(cwd, app):
    artifact = app.parent.parent / "src/binding-Probe.json"
    results = []
    for tokens in ([], ["int"], ["\\", "\r\n\t", "中👋", '","name":"x', "const char *"],
                   ["长" * 513 + "\n"], ["int"] * 32):
        output, _ = invoke(cwd, app, *tokens)
        raw = artifact.read_bytes()
        if output != f'Probe\n{len(tokens)}\n32\n'.encode():
            raise ValueError(("view lifetime", output))
        actual = json.loads(raw)
        expected = dict(address=-1, api="Probe", header="头 文件/abi\\name.h", length=0, params=tokens,
                        release="".join(map(chr, range(32))), result="const char *", sha256="abc123", target='r"x')
        if actual != expected or list(actual) != sorted(expected):
            raise ValueError(("wrong header or signature", actual))
        conflict = invoke(cwd, app, *tokens, code=1)
        if artifact.read_bytes() != raw:
            raise ValueError("overwrote existing record")
        results.append((raw, conflict))
        artifact.unlink()
    large = invoke(cwd, app, "a", "b", code=1)
    if large != (b"", b"json.stringify output is too large\n") or artifact.exists():
        raise ValueError(("output limit", large))
    return results


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("--ku", type=Path)
    parser.add_argument("--cc", default="clang")
    parser.add_argument("--providers-only", action="store_true")
    args = parser.parse_args()
    if not args.ku and not args.providers_only:
        parser.error("full differential needs --ku")
    stage = args.stage.resolve()
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        providers(root, stage)
        if not args.providers_only:
            reference = build(root, stage, args.ku.resolve(), args.cc, True)
            programs = build(root, stage, args.ku.resolve(), args.cc, False)
            baseline = None
            for i, binary in enumerate(reference + programs):
                folder = root / f"搬移 {i}"
                app = folder / "bin/app"
                app.parent.mkdir(parents=True)
                (folder / "src").mkdir()
                binary.rename(app)
                # emit-c targets the caller's cwd. Installed builds use
                # the source path relative to the relocated executable.
                result = exercise(folder / "src" if binary.name == "sanitized" else root, app)
                if baseline is not None and result != baseline:
                    raise ValueError("different bytes or write failure behavior")
                baseline = result
            print("passed descriptor bytes, argument ownership, relocation, conflict and size errors")
