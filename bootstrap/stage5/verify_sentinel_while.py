#!/usr/bin/env python3
"""Test a sentinel stream, fallible refresh, skipped body, and owner checking."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = '''fn Read(offset:int, stop:bool):str! {
    if (offset == 0) return ok("a" + "b")
    if (stop) fail "closed"
    if (offset == 2) return ok("ending" + "!")
    return ok("")
}
fn Pump(start:int, stop:bool):null! {
    offset = start
    chunk = Read(offset, stop)?
    while (chunk != "") {
        offset += chunk.byte_len()
        print(chunk)
        chunk = Read(offset, stop)?
    }
    println(offset)
    return ok(null)
}
fn main():null! {
    Pump(0, false)?
    Pump(9, false)?
    try { Pump(0, true)? }
    catch (err) { println(err.message) }
    return ok(null)
}
'''
COUNT = '''fn Count():int { return 3 }
fn main():null! {
    for i in Count() { println(i) }
    return ok(null)
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    for key in ('stage', 'previous', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    tool = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-refresh-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Pump', 'unsupported_linked_loop')
        emit(root, tool, 'Pump')
        src.write_text(PROGRAM.replace('        chunk = Read(offset, stop)?', '        offset = 1'))
        emit(root, tool, 'Pump', 'unsupported_linked_loop')
        binaries(root, args, PROGRAM, b'abending!9\n9\nabclosed\n')
        print('sentinel, repeated checked replacement, error propagation and missing refresh checked')


if __name__ == '__main__':
    main()
