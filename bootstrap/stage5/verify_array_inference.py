#!/usr/bin/env python3
"""Check unannotated array inference at local bindings without evaluating any operand twice."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries, run


PROGRAM = '''struct Paths { directory: str }
fn Next(bad: bool): str! {
    println("next")
    if (bad) { fail "bad-" + "field" }
    return ok("loaded-" + "item")
}
fn Read(&args: [str]): null! {
    println(args[0].clone())
    println(args[1].clone())
    return ok(null)
}
fn Scan(&paths: Paths, &entry: str): null! {
    scan = [paths.directory.clone() + "/graph", entry.clone()]
    Read(scan)?
    copied = [scan[0].clone(), scan[1].clone()]
    Read(copied)?
    paths2 = [entry.clone(), "tail"]
    Read(paths2)?
    labels = ["a" + "b" + "c", "d"]
    Read(labels)?
    println(entry)
    return ok(null)
}
fn Checked(first: bool, later: bool): null! {
    labels = [Next(first)? + "/data", Next(later)?]
    Read(labels)?
    return ok(null)
}
fn Observe(first: bool, later: bool): null! {
    try { Checked(first,later)?; return ok(null) }
    catch(issue) { println(issue.message); return ok(null) }
}
fn main(): null! {
    paths = Paths { directory: "test-" + "雪" }
    Scan(paths, "input.ku")?
    Observe(false,false)?
    Observe(false,true)?
    Observe(true,false)?
    return ok(null)
}
'''
EXPECTED = (
    'test-雪/graph\ninput.ku\ntest-雪/graph\ninput.ku\ninput.ku\ntail\nabc\nd\ninput.ku\n'
    'next\nnext\nloaded-item/data\nloaded-item\n'
    'next\nnext\nbad-field\nnext\nbad-field\n'
).encode()
BAD = {
    'mixed': ('rows = [source.clone() + "/x", 1]', 'linked_record_array_literal'),
    'borrowed': ('rows = [source.clone(), source]', 'linked_record_array_literal'),
    'consumed': ('rows = [source.clone(), value]; println(value)', 'unavailable_linked_binding'),
    'mixed-int': ('rows = [1 + 2, source.clone()]', 'linked_int_array_literal'),
}
UNCHANGED = [
    '''fn main(): null! { names = ["a", "b"]; println(names.len()); return ok(null) }
''',
    '''fn main(): null! {
    number = 4
    text = "abc"
    numbers = [number + 2, 3, number]
    sizes = [text.len() + 1, text.byte_len()]
    println(numbers[0])
    println(sizes[0])
    return ok(null)
}
''',
    '''fn main(): null! { println(1); return ok(null) }
''',
    '''fn main(): null! { if (1 == 1) { println(2) } return ok(null) }
''',
]


def emit(root, core, source, fn, error=None):
    (root / 'main.ku').write_text(source, encoding='utf-8')
    return tuple(run(root, core, op, 'modules.txt', fn, rejected=error)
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
        p.error('provide --stage and --ku together for binaries')
    for arg in ('core', 'previous', 'stage', 'ku'):
        if getattr(args, arg):
            setattr(args, arg, getattr(args, arg).resolve(strict=True))
    if args.stage and args.core.read_bytes() != (args.stage / 'bin/ku-bootstrap').read_bytes():
        p.error('different compiler identities')
    with TemporaryDirectory(prefix='ku-array-inference-') as tmp:
        root = Path(tmp).resolve()
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        emit(root, args.previous, PROGRAM, 'Scan', 'linked_int_array_literal')
        for fn in ('Scan', 'Checked'):
            emit(root, args.core, PROGRAM, fn)
            print(fn, 'emitted', flush=True)
        for i, case in enumerate(UNCHANGED):
            if emit(root, args.previous, case, 'main') != emit(root, args.core, case, 'main'):
                raise AssertionError(('changed prior lowering', i))
            print('unchanged plan and C', i, flush=True)
        for label, (body, reason) in BAD.items():
            case = 'fn Bad(&source: str, value: str): null! {\n' + body + '\nreturn ok(null)\n}\n'
            emit(root, args.core, case, 'Bad', reason)
            print(label, 'rejected', flush=True)
        if args.stage:
            binaries(root, args, PROGRAM, EXPECTED)
            print('field, index, variable clone, concatenation, evaluation order and cleanup passed', flush=True)


if __name__ == '__main__':
    main()
