#!/usr/bin/env python3
"""Reject escaping Views and duplicate moves, transfer owned [str] fields with no snapshot."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile


ROWS = """struct Rows { title: str
    lines: [str] }
"""
MAIN = """fn main(): null! {
    args = cli.args()?
    rows = Rows { title:"雪", lines:args }
    title = rows.title
    lines = rows.lines
    println(title)
    println(lines.len())
    return ok(null)
}
"""
VALID = {
    "parts": ROWS + MAIN,
    "nested": ROWS + "struct Page { rows: Rows }\n" + MAIN.replace(
        "    title = rows.title\n    lines = rows.lines",
        "    page = Page { rows: rows }\n    title = page.rows.title\n    lines = page.rows.lines"),
    "retained-sibling": ROWS + MAIN.replace("    title = rows.title\n", "").replace(
        "    println(title)", "    println(rows.title)"),
}
VECTORS = [(), ("snow",), ("🇨🇳", "", "中文 空格"), ("x",) * 48]
BAD = {
    "borrowed": (ROWS + """fn Walk(&rows: Rows): null! {
    lines = rows.lines
    println(lines.len())
    return ok(null)
}
""", "Walk", b"linked_view_escape"),
    "twice": (VALID["parts"].replace("    println(title)", "    second = rows.lines\n    println(title)"),
              "main", b"linked_moved_member"),
}
UNCHANGED = {
    "read": VALID["parts"].replace("    lines = rows.lines\n", "").replace("lines.len()", "rows.lines.len()"),
    "scalar": "fn main(): null! { println(10) return ok(null) }\n",
}


def check_move(code):
    # A declaration and later clear must refer to precisely the same lvalue.
    pattern = rb"    (l[0-9]+) = (\(\*\(&\([a-z][0-9]+(?:\.f[0-9]+)+\)\)\));\n    \2 = \(KuGuardStringArray\)\{0\};"
    matched = re.search(pattern, code)
    if not matched or b"ku_managed_source_drop(&" + matched[1] + b");" not in code:
        raise ValueError("missing owner transfer, source zeroing or destination cleanup")
    if b"ku_linked_str_array_clone_strings(" in code:
        raise ValueError("unrequested array snapshot")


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


def native(folder, args):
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
        oracle = ("雪\n" + str(len(vector)) + "\n").encode()
        for exe in ('oracle', 'checked'):
            if invoke(folder.parent, folder / exe, *vector) != oracle:
                raise ValueError((exe, vector, 'move result changed'))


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
    with tempfile.TemporaryDirectory(prefix="member-move-") as temp:
        for key in (*VALID, *BAD, *UNCHANGED):
            target = "main"
            if key in BAD:
                body, target, diagnostic = BAD[key]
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
                    if b"linked_view_escape" not in err:
                        raise ValueError((key, "expected original field rejection", err))
                plan, code = emit(root, args.core, target, False)
                if json.loads(plan)["mode"] != "linked-null":
                    raise ValueError((key, "wrong provider"))
                check_move(code)
                if args.stage:
                    native(root, args)
            else:
                for err in emit(root, args.core, target, True):
                    if diagnostic not in err:
                        raise ValueError((key, "wrong diagnostic", err))
            print(key, "verified", flush=True)


if __name__ == "__main__":
    main()
