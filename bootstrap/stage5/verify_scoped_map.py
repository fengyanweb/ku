#!/usr/bin/env python3
"""Verify lexical map lifetimes on re-entry, early exits, and checked failures."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_dictionary_logic import invoke
from verify_int_iteration import emit

PROGRAM = '''fn Visit(active: bool): null! {
    if (active) {
        keys = {}
        keys["key"] = 88
        n = keys.get_or("key", 0).as_int()?
        println(n)
    }
    for i in 4 {
        row = {}
        if (row.get_or("entry", 0) != 0) fail "stale entry"
        value = i + 1
        row["entry"] = value
        if (i == 1) continue
        if (i == 3) break
        next = row.get_or("entry", 0).as_int()?
        println(next)
    }
    return ok(null)
}
fn Early(): null! {
    if (true) {
        values = {}
        values["present"] = 9
        if (values.get_or("present", 0) == 9) fail "expected"
    }
    return ok(null)
}
fn main(): null! {
    Visit(false)?
    Visit(true)?
    try { Early()? } catch (e) { println(e.message) }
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
    with TemporaryDirectory(prefix='ku-scoped-map-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        for fn in ('Visit', 'Early'):
            emit(root, args.previous, fn, 'empty object has no fixed layout')
            emit(root, tool, fn)
        # A region-local dictionary cannot flow out through its name.
        broken = PROGRAM.replace('    for i in 4', '    println(keys.get_or("key",0).as_int()?)\n    for i in 4')
        src.write_text(broken)
        invoke(root, args.ku, 'check', src, reject=True)
        invoke(root, args.stage / 'bin/ku-stage5', 'check', src, reject=True)
        output = root / 'invalid'
        invoke(root, args.stage / 'bin/ku-stage5', 'build', src, '-o', output, reject=True)
        if output.exists():
            raise AssertionError('escaped dictionary produced a binary')
        binaries(root, args, PROGRAM, b'1\n3\n88\n1\n3\nexpected\n')
        print('passed scoped map, re-entry, continue, break and error propagation')


if __name__ == '__main__':
    main()
