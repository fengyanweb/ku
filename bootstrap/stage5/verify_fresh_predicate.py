#!/usr/bin/env python3
"""Exercise selected and skipped direct calls whose arguments own temporary strings."""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile


HEADER = '''import { cli } from "std"
fn IsDigit(ch: str): bool {
    return ch != "" && "0123456789".contains(ch)
}
fn Same(left: str, right: str): bool {
    return left == right
}
'''
SOURCE = HEADER + '''fn main(): null! {
    chars = cli.args()?
    if (chars.len() > 1) {
        for i in 3 {
            if (chars[0].clone() == "." && IsDigit(chars[1].clone())) {
                println(i)
            }
        }
    }
    if (chars.len() < 2 || Same(chars[0].clone(), chars[1].clone())) {
        println("equal or short")
    }
    println(chars.len())
    return ok(null)
}
'''
VECTORS = [((), b'equal or short\n0\n'), (('.',), b'equal or short\n1\n'),
           (('.', '9'), b'0\n1\n2\n2\n'), (('.', ''), b'2\n'),
           (('雪', '雪'), b'equal or short\n2\n'), (('x', '8'), b'2\n')]
BAD = {
    'borrowed': HEADER + '''fn main(): null! {
    chars = cli.args()?
    if (chars.len() > 0 && IsDigit(chars[0])) { println(1) }
    return ok(null)
}
''',
    'outer': HEADER + '''fn main(): null! {
    chars = cli.args()?
    named = "9".clone()
    if (chars.len() > 0 && IsDigit(named)) { println(1) }
    println(named)
    return ok(null)
}
''',
}
STABLE = '''import { cli } from "std"
fn IsLarge(count: int): bool { return count > 3 }
fn main(): null! {
    chars = cli.args()?
    if (chars.len() > 0 && IsLarge(chars.len())) { println(1) }
    return ok(null)
}
'''


def run(root, *cmd, error=None):
    p = subprocess.run(cmd, cwd=root, stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
    if error is not None:
        if p.returncode == 1 and not p.stdout and b'|' + error + b'|' in p.stderr:
            return p.stderr
    elif p.returncode == 0 and not p.stderr:
        return p.stdout
    raise AssertionError((root.name, cmd, p.returncode, p.stdout[:180], p.stderr[:400]))


def emit(root, core, error=None):
    return tuple(run(root, core, op, 'modules.txt', 'main', error=error)
                 for op in ('emit-unit-plan', 'emit-unit'))


def check_moves(code):
    # The two signatures consume one and two strings. The callee owns each
    # argument after invocation, including an invocation inside a loop.
    calls = re.findall(rb'bool predicate\d+ = \w+\((t\d+(?:, t\d+)*)\);\n((?:    t\d+ = \(KuProjectionString\)\{0\};\n)+)', code)
    if sorted(len(args.split(b', ')) for args, _ in calls) != [1, 2]:
        raise AssertionError('missing temporary transfers')
    for args, clear in calls:
        if clear != b''.join(b'    ' + slot + b' = (KuProjectionString){0};\n' for slot in args.split(b', ')):
            raise AssertionError('pending owner cleared incorrectly')


def check_program(root, args):
    app = root / 'main.ku'
    out = root / 'emitted'
    exe = args.stage / 'bin/ku-stage5'
    run(root, args.ku, 'build', '--release', '--offline', app, '-o', root / 'oracle')
    run(root, exe, 'build', app, '--cc', args.cc, '-o', root / 'linked')
    run(root, exe, 'emit-c', app, '-o', out)
    run(root, args.cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
        '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include',
        *sorted(out.glob('provider-*/unit.c')), '-o', root / 'checked')
    app.unlink()
    for vector, expected in VECTORS:
        for name in ('oracle', 'linked', 'checked'):
            if run(root.parent, root / name, *vector) != expected:
                raise AssertionError((vector, name, 'wrong short-circuit behavior'))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('core', type=Path)
    p.add_argument('--previous', type=Path, required=True)
    p.add_argument('--stage', type=Path)
    p.add_argument('--ku', type=Path)
    p.add_argument('--cc', default='clang')
    a = p.parse_args()
    if bool(a.stage) != bool(a.ku):
        p.error('use --stage together with --ku')
    for key in ('core', 'previous', 'stage', 'ku'):
        if getattr(a, key):
            setattr(a, key, getattr(a, key).resolve(strict=True))
    if a.stage and (a.stage / 'bin/ku-bootstrap').read_bytes() != a.core.read_bytes():
        p.error('mixed compiler identities')
    with tempfile.TemporaryDirectory(prefix='ku-predicate-') as directory:
        for name, text in {'fresh': SOURCE, **BAD, 'scalar': STABLE}.items():
            root = Path(directory).resolve() / name
            root.mkdir()
            (root / 'main.ku').write_text(text, encoding='utf-8')
            (root / 'modules.txt').write_bytes(b'main.ku\n')
            if name in BAD:
                emit(root, a.core, b'read_after_owned_transfer' if name == 'outer' else b'linked_view_move')
            elif name == 'scalar':
                if emit(root, a.core) != emit(root, a.previous):
                    raise AssertionError('changed scalar predicate plan or code')
            else:
                emit(root, a.previous, b'linked_readonly_call')
                check_moves(emit(root, a.core)[1])
                if a.stage:
                    check_program(root, a)
            print(name, 'verified', flush=True)


if __name__ == '__main__':
    main()
