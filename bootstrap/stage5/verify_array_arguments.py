#!/usr/bin/env python3
"""Exercise contextual string-array argument lowering and cleanup on a failed call."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries, run


PREFIX = '''fn Capture(&args: [str], &cwd: str, seconds: int): null! {
    println(args[0].clone())
    println(args[1].clone())
    println(args[2].clone())
    println(cwd)
    println(seconds)
    return ok(null)
}
fn Own(args: [str]): null! {
    println(args[0].clone())
    println(args[1].clone())
    return ok(null)
}
fn BorrowAndTake(&name: str, args: [str]): null! {
    println(name)
    println(args.len())
    return ok(null)
}
'''
PROGRAM = PREFIX + '''fn Next(bad: bool): str! {
    println("next")
    if (bad) { fail "checked-" + "error" }
    return ok("ok-" + "str")
}
fn Probe(&compiler: str, first: bool, later: bool): null! {
    Capture([compiler.clone(), "-I", Next(first)? + "/x"], Next(later)?, 20)?
    println(compiler)
    return ok(null)
}
fn Attempt(first: bool, later: bool): null! {
    try { Probe("雪", first, later)?; return ok(null) }
    catch (problem) { println(problem.message); return ok(null) }
}
fn Owned(&arg: str): null! {
    Own([arg.clone(), arg.clone() + "/end"])?
    Own([Next(false)?, "done"])?
    Own(["first" + "-item", "last"])?
    println(arg)
    return ok(null)
}
fn main(): null! {
    Attempt(false,false)?
    Attempt(true,false)?
    Attempt(false,true)?
    Owned("input")?
    return ok(null)
}
'''
EXPECTED = (
    'next\nnext\n雪\n-I\nok-str/x\nok-str\n20\n雪\n'
    'next\nchecked-error\n'
    'next\nnext\nchecked-error\n'
    'input\ninput/end\nnext\nok-str\ndone\nfirst-item\nlast\ninput\n'
).encode()
BAD = {
    'mixed': ('Own([source.clone(), 1])?', 'linked_record_array_literal'),
    'borrowed': ('Own([source.clone(), source])?', 'linked_record_array_literal'),
    'consumed': ('Own([source.clone(), value])?; println(value)', 'unavailable_linked_binding'),
    'stale-view': ('BorrowAndTake(value, [source.clone(), value])?', 'linked_view_move'),
}
UNCHANGED = [
    PREFIX + '''fn main(): null! { Capture(["one", "two", "three"], "", 1)?; return ok(null) }
''',
    '''fn Numbers(&args:[int]):null! { println(args.len()); return ok(null) }
fn main():null! { Numbers([1, 3, 5])?; return ok(null) }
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
    with TemporaryDirectory(prefix='ku-array-arguments-') as tmp:
        root = Path(tmp).resolve()
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        emit(root, args.previous, PROGRAM, 'Probe', 'linked_int_array_literal')
        for fn in ('Probe', 'Owned'):
            emit(root, args.core, PROGRAM, fn)
            print(fn, 'emitted', flush=True)
        for i, case in enumerate(UNCHANGED):
            if emit(root, args.previous, case, 'main') != emit(root, args.core, case, 'main'):
                raise AssertionError(('changed prior lowering', i))
            print('unchanged plan and C', i, flush=True)
        for label, (body, reason) in BAD.items():
            case = PREFIX + 'fn Bad(&source: str, value: str): null! {\n' + body + '\nreturn ok(null)\n}\n'
            emit(root, args.core, case, 'Bad', reason)
            print(label, 'rejected', flush=True)
        if args.stage:
            binaries(root, args, PROGRAM, EXPECTED)
            print('owner, View, partial initialization and later-argument failures passed', flush=True)


if __name__ == '__main__':
    main()
