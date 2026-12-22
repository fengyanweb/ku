#!/usr/bin/env python3
"""Exercise direct owned [str] field iteration without releasing or modifying its parent."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile


RECORD = '''struct Rows {
    lines: [str]
    title: str
}
'''
BODY = '''fn main(): null! {
    lines = cli.args()?
    rows = Rows {lines: lines, title: "title"}
    for line in rows.lines {
        if (line == "skip") continue
        if (line == "stop") break
        println(line)
    }
    println(rows.lines.len())
    println(rows.title)
    return ok(null)
}
'''
VALID = {
    'field': RECORD + BODY,
    'nested': RECORD + 'struct Page { rows: Rows }\n' + BODY.replace(
        '    for line in rows.lines', '    page = Page { rows: rows }\n    for line in page.rows.lines'
    ).replace('println(rows.', 'println(page.rows.'),
}
VECTORS = [(), ('skip',), ('雪', 'skip', '', 'ab', 'stop', 'last'), ('x',) * 24]
VIEW = RECORD + '''fn Walk(&rows: Rows):null! {
    for line in rows.lines { println(line) }
    return ok(null)
}
'''
MOVED = RECORD + BODY.replace('    for line', '    moved = rows\n    for line')
OUTER = RECORD + BODY.replace('        if (line == "skip")', '        gone = rows.title\n        if (line == "skip")')
UNUSED = '''fn main():null! {println(10) return ok(null)}\n'''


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
        lines = []
        for value in vector:
            if value == 'stop':
                break
            if value != 'skip':
                lines.append(value)
        oracle = ('\n'.join([*lines, str(len(vector)), 'title']) + '\n').encode()
        for exe in ('oracle', 'checked'):
            if invoke(folder.parent, folder / exe, *vector) != oracle:
                raise ValueError((exe, vector, 'iteration result changed'))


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
    cases = {**VALID, 'borrowed': VIEW, 'moved': MOVED, 'outer': OUTER, 'unused': UNUSED}
    with tempfile.TemporaryDirectory(prefix='field-loop-') as temp:
        for key, body in cases.items():
            target = 'Walk' if key == 'borrowed' else 'main'
            root = Path(temp).resolve() / key
            root.mkdir()
            (root / 'modules.txt').write_bytes(b'main.ku\n')
            (root / 'main.ku').write_text('import { cli } from "std"\n' + body, encoding='utf-8')
            if key == 'unused':
                if emit(root, args.previous, target, False) != emit(root, args.core, target, False):
                    raise ValueError('ordinary scalar provider plan or C changed')
            elif key in VALID:
                for err in emit(root, args.previous, target, True):
                    if b'linked_record_for_source' not in err:
                        raise ValueError((key, 'original did not reproduce', err))
                plan, code = emit(root, args.core, target, False)
                if json.loads(plan)['mode'] != 'linked-null':
                    raise ValueError((key, 'wrong lowering path'))
                if not all(token in code for token in (b'ku_linked_str_array_clone_strings(', b'continue;', b'break;')):
                    raise ValueError((key, 'missing original iteration semantics'))
                if args.stage:
                    native(root, args)
            elif key == 'borrowed':
                # Unsupported Views must not acquire ownership just because
                # their fields were selected. This is not a language ban.
                old = emit(root, args.previous, target, True)
                if old != emit(root, args.core, target, True) or b'linked_record_for_source' not in old[0]:
                    raise ValueError((key, 'changed View ownership'))
            else:
                for err in emit(root, args.core, target, True):
                    expected = (b'linked_control_move', b'linked_moved_member', b'unavailable_linked_binding')
                    if not any(e in err for e in expected):
                        raise ValueError((key, 'wrong move diagnostic', err))
            print(key, 'verified', flush=True)


if __name__ == '__main__':
    main()
