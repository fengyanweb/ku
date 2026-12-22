#!/usr/bin/env python3
"""For sources with plain owning results are evaluated once, even on an early exit."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = '''fn Values(n:int):[str] {
    println("values")
    items:[str]=[]
    for k in n { items=items.push("v"+str(k)) }
    return items
}
fn Numbers():[int] {
    println("numbers")
    a:[int]=[]
    a=a.push(8)
    return a
}
fn Visit(n:int):null! {
    for word in Values(n) {
        if (word=="v0") continue
        println(word)
        if (word=="v2") break
    }
    return ok(null)
}
fn main():null! {
    Visit(0)?
    Visit(5)?
    for i in Numbers() { println(i) }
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
    with TemporaryDirectory(prefix='ku-owned-return-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        for fn in ('Visit', 'main'):
            emit(root, args.previous, fn, 'unsupported_linked_for')
            emit(root, tool, fn)
        src.write_text(COUNT.replace('Count():int { return 3', 'Count():bool { return false'))
        emit(root, tool, 'main', 'unsupported_linked_for')
        binaries(root, args, PROGRAM, b'values\nvalues\nv1\nv2\nnumbers\n8\n')
        print('passed one evaluation, empty array, continue, break and unchanged count')


if __name__ == '__main__':
    main()
