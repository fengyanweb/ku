#!/usr/bin/env python3
"""Check short-circuiting when a later operand unwraps a checked call."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries, run


PROGRAM = '''fn Real(&path: str, bad: bool): str! {
    println("real")
    if (bad) { fail "bad-" + "path" }
    return ok(path.clone())
}
fn Digest(&path: str): str! {
    println("digest")
    return ok(path.clone())
}
fn Ready(&path: str): bool! {
    println("ready")
    return ok(path != "")
}
fn Decide(skip: bool, bad: bool, expected: str): null! {
    path = "a-" + "b"
    if (skip || Real(path, bad)? != path || Digest(path)? != expected) {
        println("different")
    } else {
        println("equal")
    }
    if (!skip && Ready(path)? && Digest(path)? == Real(path,false)?) {
        println("selected")
    }
    println(path)
    return ok(null)
}
fn Attempt(skip: bool, bad: bool, expected: str): null! {
    try { Decide(skip,bad,expected.clone())?; return ok(null) }
    catch (problem) { println(problem.message); return ok(null) }
}
fn Mixed(enabled: bool): null! {
    rows = {}
    key = "name"
    rows[key] = 9
    path = "d-" + "e"
    if (rows.get_or(key, 0).as_int()? == 9 && (enabled || Real(path,false)? == path)) {
        println("map")
    }
    return ok(null)
}
fn main(): null! {
    Attempt(true,true,"skipped")?
    Attempt(false,true,"failure")?
    Attempt(false,false,"a-b")?
    Attempt(false,false,"other")?
    Mixed(true)?
    Mixed(false)?
    return ok(null)
}
'''
EXPECTED = (
    b'different\na-b\n'
    b'real\nbad-path\n'
    b'real\ndigest\nequal\nready\ndigest\nreal\nselected\na-b\n'
    b'real\ndigest\ndifferent\nready\ndigest\nreal\nselected\na-b\n'
    b'map\nreal\nmap\n'
)
BAD = {
    'outer': ('Take(value)?', 'linked_control_move'),
    'field': ('Take(data.label)?', 'linked_control_move'),
    'wrong': ('Real(value, false)? != 3', 'linked_checked_comparison'),
    'not-bool': ('Digest(value)?', 'linked_guard_type'),
}
PREFIX = PROGRAM[:PROGRAM.index('fn Decide')] + '''struct Info { label:str }
fn Take(owned: str):bool! { return ok(owned != "") }
fn Bad(enabled: bool, value:str, data: Info): null! {
'''
UNCHANGED = [
    '''fn main(): null! {
    n = 3
    if (n > 1 && n < 4 || n == 9) { println("pass") }
    return ok(null)
}
''',
    '''fn main(): null! {
    table = {}
    key = "name"
    table[key] = 7
    if (table.get_or(key, 0).as_int()? == 7 || table.get_or(key, 2) == 1) { println("ok") }
    return ok(null)
}
''',
]


def emit(root, core, source, function, error=None):
    (root / 'main.ku').write_text(source, encoding='utf-8')
    return tuple(run(root, core, op, 'modules.txt', function, rejected=error)
                 for op in ('emit-unit-plan', 'emit-unit'))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('core', type=Path)
    p.add_argument('--previous', type=Path, required=True)
    p.add_argument('--stage', type=Path)
    p.add_argument('--ku', type=Path)
    p.add_argument('--cc', default='cc')
    p.add_argument('--sanitize', action='store_true')
    args = p.parse_args()
    if bool(args.stage) != bool(args.ku) or (args.sanitize and not args.stage):
        p.error('provide --stage and --ku together for binary checks')
    for arg in ('core', 'previous', 'stage', 'ku'):
        if getattr(args, arg):
            setattr(args, arg, getattr(args, arg).resolve(strict=True))
    if args.stage and args.core.read_bytes() != (args.stage / 'bin/ku-bootstrap').read_bytes():
        p.error('different compiler identities')
    with TemporaryDirectory(prefix='ku-lazy-checked-') as tmp:
        root = Path(tmp).resolve()
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        for fn in ('Decide', 'Mixed'):
            emit(root, args.previous, PROGRAM, fn, 'unsupported_linked_read')
            emit(root, args.core, PROGRAM, fn)
            print(fn, 'emitted', flush=True)
        for i, case in enumerate(UNCHANGED):
            if emit(root, args.previous, case, 'main') != emit(root, args.core, case, 'main'):
                raise AssertionError(('unchanged lowering', i))
            print('byte-identical plan and C', i, flush=True)
        for name, (expr, reason) in BAD.items():
            body = '    if (enabled && ' + expr + ') { println("x") }\n    return ok(null)\n}\n'
            emit(root, args.core, PREFIX + body, 'Bad', reason)
            print(name, 'rejected', flush=True)
        if args.stage:
            binaries(root, args, PROGRAM, EXPECTED)
            print('six lazy and checked cases passed', flush=True)


if __name__ == '__main__':
    main()
