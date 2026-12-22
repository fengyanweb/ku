"""Checked scalar additions on the left of == or != in lazy and direct conditions."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries
from verify_int_iteration import emit


PROGRAM = '''struct Label { text:str }
fn Part(n:int):str! {
    println("part")
    if (n<0) fail "bad left"
    return ok("a"+"b")
}
fn Suffix(bad:bool):str! {
    println("suffix")
    if (bad) fail "bad right"
    return ok("ab"+"!")
}
fn Read(skip:bool,n:int,&label:Label):null! {
    if (skip || Part(n)?+"!"!=label.text) println("different")
    if (!skip && Part(n)?+"!"+"."==label.text+".") println("same")
    println(label.text)
    return ok(null)
}
fn Compare(n:int,bad:bool):null! {
    if (Part(n)?+"!"==Suffix(bad)?) println("equal")
    return ok(null)
}
fn main():null! {
    label=Label{text:"ab"+"!"}
    Read(true,-1,label)?
    Read(false,1,label)?
    try { Read(false,-1,label)? } catch (err) { println(err.message) }
    try { Compare(-1,true)? } catch (e) { println(e.message) }
    try { Compare(1,true)? } catch (problem) { println(problem.message) }
    Compare(1,false)?
    println(label.text)
    return ok(null)
}
'''
EXPECTED = (b'different\nab!\npart\npart\nsame\nab!\npart\nbad left\n'
            b'part\nbad left\npart\nsuffix\nbad right\npart\nsuffix\nequal\nab!\n')
MOVED = '''fn Take(value:str):str! { return ok(value) }
fn Read(skip:bool):null! {
    name="a"+"b"
    expected="ab"+"!"
    if (skip || Take(name)?+"!"==expected) println("match")
    println(expected)
    return ok(null)
}
'''


def main():
    if not __debug__:
        raise SystemExit('assertions required')
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('stage', type=Path)
    cli.add_argument('--previous', type=Path, required=True)
    cli.add_argument('--ku', type=Path, required=True)
    cli.add_argument('--sanitize', action='store_true')
    cli.add_argument('--cc', default='clang')
    args = cli.parse_args()
    for key in ('stage', 'previous', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    tool = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='checked-lhs-') as td:
        root = Path(td)
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        entry = root / 'main.ku'
        entry.write_text(PROGRAM.replace('Part(n)?', '"ab"'))
        assert emit(root, tool, 'Read') == emit(root, args.previous, 'Read')
        entry.write_text(PROGRAM)
        for fn in ('Read', 'Compare'):
            emit(root, args.previous, fn, 'unsupported_linked_read')
            emit(root, tool, fn)
        entry.write_text(PROGRAM.replace('!=label.text', '!=1'))
        emit(root, tool, 'Read', 'linked_checked_comparison')
        entry.write_text(MOVED)
        emit(root, tool, 'Read', 'linked_control_move')
        binaries(root, args, PROGRAM, EXPECTED)
    print('checked left concat, skip, short circuit, cleanup, errors, type and ownership guards')


if __name__ == '__main__':
    main()
