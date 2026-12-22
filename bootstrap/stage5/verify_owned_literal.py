#!/usr/bin/env python3
"""Check type inference, exact-once evaluation and ownership for arrays of records."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = '''struct Part { tag:str }
struct Box { inner:Part }
struct Different { tag:str }
fn Read(&source:Box):null! {
    copies = [source.inner.clone(), Part { tag:"tail" }]
    second = [copies[1].clone()]
    println(copies[0].tag)
    println(second[0].tag)
    println(source.inner.tag)
    return ok(null)
}
fn New(bad:bool):Part! {
    println("new")
    if (bad) fail "failed"
    return ok(Part { tag:"made" + "-once" })
}
fn Build(bad:bool):null! {
    pieces = [New(false)?, New(bad)?]
    println(pieces[0].tag)
    return ok(null)
}
fn main():null! {
    box = Box { inner:Part { tag:"outer" + "-name" } }
    Read(box)?
    Build(false)?
    try { Build(true)? }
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
    with TemporaryDirectory(prefix='ku-owned-literal-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Read', 'linked_record_array_literal')
        emit(root, tool, 'Read')
        emit(root, tool, 'Build')
        # Keep distinct nominal types distinct even with identical fields.
        for invalid in ('Different { tag:"tail" }', 'source.inner', '"text"'):
            src.write_text(PROGRAM.replace('Part { tag:"tail" }', invalid))
            emit(root, tool, 'Read', 'linked_record_array_literal')
        binaries(root, args, PROGRAM, b'outer-name\ntail\nouter-name\nnew\nnew\nmade-once\nnew\nnew\nfailed\n')
        print('passed cloned field and index, nominal checks, fresh structs and fallible construction')


if __name__ == '__main__':
    main()
