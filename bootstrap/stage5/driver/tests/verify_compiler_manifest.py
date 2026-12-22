"""Compare the Ku launcher's provider records to the native object encoder."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

SRC = Path(__file__).resolve().parents[1] / "src"
SOURCE = "compiler_manifest.ku"
RECORD = "interop_record.ku"
# The CLI supplies an immutable path table, then the selected import lines.
# An empty line in the selection must not consume an ordinal.
MAIN = r'''fn main(): null! {
    args = cli.args()?
    paths: [str] = []
    hashes: [str] = []
    items: [str] = []
    selected = false
    i = 0
    while (i < args.len()) {
        if (selected) {
            items = items.push(args[i].clone())
        } else {
            if (args[i] == "--") {
                selected = true
            } else {
                paths = paths.push(args[i].clone())
                hashes = hashes.push("digest-" + str(i))
            }
        }
        i = i + 1
    }
    entry = items[0].clone()
    PrintManifest(paths, hashes, items, entry)?
    controls = LinkPlanJsonControls()?
    PrintIdentity(controls, entry)?
    return ok(null)
}
'''
# Original string dictionary algorithm. Use the same Stage 0 encoder and the
# original distinct-key, 64-item and missing-entry tests as core.ku.
BEFORE = r'''fn PrintManifest(&paths: [str], &values: [str], &items: [str], &entry: str): null! {
    hashes = {}
    count = 0
    for item in items.clone() {
        if (item == "") continue
        i = 0
        while (i < paths.len() && paths[i] != item) { i += 1 }
        if (i >= paths.len() || count == 64 || hashes.get_or(item, "") != "") fail "unexpected compiler import: " + item
        hashes[item] = values[i].clone()
        count += 1
    }
    println(json.encode(hashes)?)
    println(hashes.get_or(entry.clone(), "").as_str()?)
    return ok(null)
}

fn PrintIdentity(&controls:str, &entry:str): null! {
    identity = {commit:"commit", sha256:"binary", producer_sha256:"producer",
        ledger_sha256:"ledger", c_compiler:controls.clone(), c_target:entry.clone()}
    println(json.encode(identity)?)
    return ok(null)
}
'''
AFTER = r'''fn PrintManifest(&paths: [str], &values: [str], &items: [str], &entry: str): null! {
    text = ManifestSources(paths, values, items)?
    index = ManifestIndex(paths, entry)?
    println(text)
    println(values[index].clone())
    return ok(null)
}

fn PrintIdentity(&controls:str, &entry:str): null! {
    text = CompilerIdentity("commit", "binary", "producer", "ledger", controls, entry)?
    println(text)
    return ok(null)
}
'''


def invoke(cwd, *args, code=0):
    p = subprocess.run(args, cwd=cwd, stdin=subprocess.DEVNULL,
                       capture_output=True, timeout=120)
    if p.returncode != code or (not code and p.stderr) or (code and not p.stderr):
        raise ValueError((args[:3], p.returncode, p.stderr[:500]))
    if b"Sanitizer" in p.stderr or b"runtime error:" in p.stderr:
        raise ValueError((args[:3], p.stderr[:500]))
    return p.stdout, p.stderr


def source_copy(root):
    for name in (SOURCE, RECORD):
        shutil.copyfile(SRC / name, root / name)


def emit_providers(root, compiler):
    source_copy(root)
    modules = root / "modules.txt"
    modules.write_text(SOURCE + "\n" + RECORD + "\n", encoding="utf-8")
    names = re.findall(r"^fn (\w+)\(", (root / SOURCE).read_text(encoding="utf-8"), re.M)
    if not {"ManifestIndex", "ManifestSources", "CompilerIdentity"} <= set(names):
        raise ValueError("missing exports")
    for name in names:
        data, _ = invoke(root, compiler, "emit-unit-plan", modules.name, name)
        decl = json.loads(data)["export"]
        code, _ = invoke(root, compiler, "emit-unit", modules.name, name)
        if decl["source_name"] != name or decl["symbol"].encode() + b"(" not in code:
            raise ValueError((name, "provider symbol mismatch"))
        print("emitted", name, flush=True)


def compile_program(root, stage, ku, cc, reference):
    project = root / ("reference" if reference else "current")
    project.mkdir()
    entry = project / "main.ku"
    result = project / "app"
    text = 'import { cli } from "std"\n'
    if reference:
        record = (SRC / RECORD).read_text(encoding="utf-8")
        left = record.index("fn LinkPlanJsonControls(")
        text += record[left:record.index("\n}\n", left) + 3] + BEFORE
    else:
        text += 'import { LinkPlanJsonControls } from "./interop_record.ku"\n'
        text += 'import { ManifestIndex, ManifestSources, CompilerIdentity } from "./compiler_manifest.ku"\n'
        text += AFTER
        source_copy(project)
    entry.write_text(text + MAIN, encoding="utf-8")
    if reference:
        invoke(project, ku, "build", entry, "--offline", "--release", "-o", result)
        return [result]
    tool = stage / "bin/ku-stage5"
    invoke(project, tool, "check", entry, "--root", project)
    invoke(project, tool, "build", entry, "--root", project, "--cc", cc, "-o", result)
    emitted = project / "portable"
    invoke(project, tool, "emit-c", entry, "--root", project, "-o", emitted)
    checked = project / "checked"
    invoke(project, cc, "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-pedantic-errors",
           "-D_POSIX_C_SOURCE=200809L", "-D_XOPEN_SOURCE=700", "-fsanitize=address,undefined",
           "-fno-sanitize-recover=all", "-I", emitted / "include",
           *sorted(emitted.glob("provider-*/unit.c")), "-o", checked)
    return [result, checked]


def check(root, app):
    words = ['a.ku', 'a.ku.ku', '2.ku', 'a0.ku', 'é.ku', '🕊.ku', 'e\u0301.ku', '空 格.ku',
             'slash\\quote".ku', '\tctrl.ku', '\x01.ku', 'long/' + 'z' * 498 + '.ku']
    limit = [f'unit-{i}.ku' for i in range(65)]
    records = []
    for paths, names in [(words, [words[0]]), (words, words[::-1]),
                         (words, [words[3], '', words[1], words[0], '']),
                         (limit, limit[63::-1])]:
        output, _ = invoke(root, app, *paths, "--", *names)
        raw, digest, identity, empty = output.split(b"\n")
        expected = {s: f'digest-{paths.index(s)}' for s in names if s}
        obj = json.loads(raw)
        if obj != expected or list(obj) != sorted(expected) or digest.decode() != expected[names[0]] or empty:
            raise ValueError("wrong selection, ordering or entry digest")
        if json.loads(identity) != dict(commit="commit", sha256="binary", producer_sha256="producer",
                                        ledger_sha256="ledger", c_compiler="".join(map(chr, range(32))),
                                        c_target=names[0]):
            raise ValueError("incorrect producer identity")
        records.append(output)
    for names, key in [([words[0], 'not-listed.ku'], 'not-listed.ku'),
                       ([words[0], words[1], words[0]], words[0]), (limit, limit[-1])]:
        paths = limit if names is limit else words
        stdout, stderr = invoke(root, app, *paths, "--", *names, code=1)
        if stdout or stderr != ("unexpected compiler import: " + key + "\n").encode():
            raise ValueError((stdout[:200], stderr[:200]))
        records.append(stderr)
    return records


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("--ku", type=Path)
    parser.add_argument("--providers-only", action="store_true")
    parser.add_argument("--cc", default="clang")
    args = parser.parse_args()
    if not args.providers_only and not args.ku:
        parser.error("full differential needs --ku")
    stage = args.stage.resolve()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        emit_providers(root, stage / "bin/ku-bootstrap")
        if not args.providers_only:
            before, = compile_program(root, stage, args.ku.resolve(), args.cc, True)
            baseline = check(root, before)
            for binary in compile_program(root, stage, args.ku.resolve(), args.cc, False):
                moved = binary.rename(root / ("移 动-" + binary.name))
                if check(root, moved) != baseline:
                    raise ValueError("manifest, identity or failure bytes differ")
            print("verified 4 manifest/identity pairs and 3 failures against native including sanitizers")
