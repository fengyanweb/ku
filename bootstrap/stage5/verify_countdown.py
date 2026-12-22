#!/usr/bin/env python3
"""Reverse-scan lowering must check the first decrement and all subsequent writes."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile


BASE = """fn main(): null! {
    args = cli.args()?
    n = args.len()
    while (n > 0) {
        n -= 1
        println(n)
    }
    println(n)
    return ok(null)
}
"""
VALID = {
    "subassign": BASE,
    "assign": BASE.replace("n -= 1", "n = n - 1"),
    "index": BASE.replace("        println(n)", "        println(args[n])"),
}
VECTORS = [(), ("snow",), ("🇨🇳", "", "中文 空格"), ("x",) * 48]
BAD = {
    "nested-write": BASE.replace("        println(n)", "        if (n == 1) { n = 3 }"),
    "trailing-write": BASE.replace("        println(n)", "        n = 3"),
    "wrong-variable": BASE.replace("n -= 1", "m = n - 1"),
    "wrong-stride": BASE.replace("n -= 1", "n -= 2"),
    "increment": BASE.replace("n -= 1", "n += 1"),
    "conditional": BASE.replace("n -= 1", "if (n == 2) n -= 1"),
    "no-step": BASE.replace("        n -= 1", "        m = n"),
}
UNCHANGED = {
    "normal": BASE.replace("        n -= 1\n        println(n)", "        println(n)\n        n -= 1"),
    "short": BASE.replace("        println(n)\n", ""),
}


def invoke(root, *args, denied=False):
    p = subprocess.run(args, cwd=root, stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
    if denied:
        if p.returncode != 1 or p.stdout or not p.stderr:
            raise ValueError((args, p.returncode, p.stdout[:256], p.stderr[:256]))
        return p.stderr
    if p.returncode or p.stderr:
        raise ValueError((args, p.returncode, p.stdout[:256], p.stderr[:256]))
    return p.stdout


def emit(root, producer, name, denied):
    plan = invoke(root, producer, 'emit-unit-plan', 'modules.txt', name, denied=denied)
    code = invoke(root, producer, 'emit-unit', 'modules.txt', name, denied=denied)
    return plan, code


def native(folder, args, key):
    app = folder / 'main.ku'
    emitted = folder / 'emitted'
    invoke(folder, args.ku, 'build', '--release', '--offline', app, '-o', folder / 'oracle')
    invoke(folder, args.stage / 'bin/ku-stage5', 'emit-c', app, '-o', emitted)
    units = sorted(emitted.glob('provider-*/unit.c'))
    invoke(folder, args.cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
           '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', emitted / 'include',
           *units, '-o', folder / 'checked')
    app.unlink()
    for vector in VECTORS:
        reverse = list(reversed(vector)) if key == "index" else [str(i) for i in reversed(range(len(vector)))]
        oracle = ("\n".join([*reverse, "0"]) + "\n").encode()
        for exe in ('oracle', 'checked'):
            if invoke(folder.parent, folder / exe, *vector) != oracle:
                raise ValueError((exe, vector, 'reverse loop changed'))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("core", type=Path)
    parser.add_argument("--previous", required=True, type=Path)
    parser.add_argument("--stage", type=Path)
    parser.add_argument("--ku", type=Path)
    parser.add_argument("--cc", default="clang")
    args = parser.parse_args()
    if bool(args.stage) != bool(args.ku):
        parser.error('use --stage together with --ku')
    args.core = args.core.resolve(strict=True)
    args.previous = args.previous.resolve(strict=True)
    if args.stage:
        args.stage = args.stage.resolve(strict=True)
        args.ku = args.ku.resolve(strict=True)
        if args.core.read_bytes() != (args.stage / 'bin/ku-bootstrap').read_bytes():
            parser.error('core does not match candidate installation')
    with tempfile.TemporaryDirectory(prefix="head-countdown-") as temp:
        for key in (*VALID, *BAD, *UNCHANGED):
            target = "main"
            if key in BAD:
                body = BAD[key]
            else:
                body = VALID.get(key) or UNCHANGED[key]
            root = Path(temp).resolve() / key
            root.mkdir()
            (root / "modules.txt").write_bytes(b"main.ku\n")
            (root / "main.ku").write_text('import { cli } from "std"\n' + body, encoding="utf-8")
            if key in UNCHANGED:
                if emit(root, args.previous, target, False) != emit(root, args.core, target, False):
                    raise ValueError((key, "ordinary plan or C changed"))
            elif key in VALID:
                for err in emit(root, args.previous, target, True):
                    if b"unsupported_linked_countdown" not in err:
                        raise ValueError((key, "expected original countdown rejection", err))
                plan, code = emit(root, args.core, target, False)
                if json.loads(plan)["mode"] != "linked-null":
                    raise ValueError((key, "wrong provider"))
                if b"while (true)" not in code or b"break;" not in code:
                    raise ValueError((key, "missing checked loop"))
                if args.stage:
                    native(root, args, key)
            else:
                old = emit(root, args.previous, target, True)
                new = emit(root, args.core, target, True)
                if old != new or b"unsupported_linked_countdown" not in new[0]:
                    raise ValueError((key, "changed countdown diagnostic", old, new))
            print(key, "verified", flush=True)


if __name__ == "__main__":
    main()
