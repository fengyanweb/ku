#!/usr/bin/env python3
"""Keep checked additions lazy in a predicate, and compare only live strings."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries
from verify_int_iteration import emit


PROGRAM = '''fn Part(bad:bool):str! {
    println("part")
    if (bad) fail "caught"
    return ok("r" + "hs")
}
fn Read(skip:bool, bad:bool):null! {
    name = "l" + "rhs"
    if (skip || name != "l" + Part(bad)?) println("skip")
    if (!skip && name == "l" + Part(bad)?) println("equal")
    println(name)
    return ok(null)
}
fn main():null! {
    Read(true,true)?
    Read(false,false)?
    try { Read(false,true)? } catch (e) { println(e.message) }
    Read(false,false)?
    return ok(null)
}
'''
MOVE = '''fn Take(x:str):str! { return ok(x) }
fn Read(skip:bool):null! {
    name = "prefix" + "tail"
    value = "t" + "ail"
    if (skip || name == "prefix" + Take(value)?) println("same")
    println(value)
    return ok(null)
}
'''
OUTPUT = b'part\npart\nequal\nlrhs\n'


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('stage', type=Path)
    cli.add_argument('--previous', type=Path, required=True)
    cli.add_argument('--ku', type=Path, required=True)
    cli.add_argument('--sanitize', action='store_true')
    cli.add_argument('--cc', default='clang')
    args = cli.parse_args()
    for key in ('stage', 'previous', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    tool = args.stage/'bin/ku-bootstrap'
    with TemporaryDirectory() as td:
        root = Path(td)
        (root/'modules.txt').write_bytes(b'main.ku\n')
        entry = root/'main.ku'
        entry.write_text(PROGRAM)
        emit(root, args.previous, 'Read', 'unsupported_linked_read')
        emit(root, tool, 'Read')
        entry.write_text(MOVE)
        emit(root, tool, 'Read', 'read_after_owned_transfer')
        entry.write_text(MOVE.replace('    println(value)', '    println(name)'))
        emit(root, tool, 'Read', 'linked_control_move')
        binaries(root, args, PROGRAM, b'skip\nlrhs\n' + OUTPUT + b'part\ncaught\n' + OUTPUT)
        print('checked concat on skip, equality, error, recovery and moved branch passed')


if __name__ == '__main__':
    main()
