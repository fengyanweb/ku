#!/usr/bin/env python3
"""Verify lazy checked while predicates, loop re-entry and error propagation."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = '''fn Check(n:int, bad:bool):bool! {
    println(n)
    if (bad) fail "not allowed"
    return ok(n > 1)
}
fn Walk(&items:[int], bad:bool):null! {
    j = items.len()
    while (j > 0 && Check(items[j - 1], bad)?) {
        j = j - 1
    }
    println(j)
    return ok(null)
}
fn main():null! {
    a:[int] = []
    Walk(a, true)?
    a = a.push(2)
    a = a.push(3)
    Walk(a, false)?
    try { Walk(a, true)? }
    catch (err) { println(err.message) }
    a = a.push(1)
    Walk(a, false)?
    return ok(null)
}
'''
MOVED = '''fn Eat(s:str):bool! {
    return ok(s.len() > 0)
}
fn main():null! {
    word = "one" + "use"
    j = 2
    while (j > 0 && Eat(word)?) { j = j - 1 }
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
    with TemporaryDirectory(prefix='ku-checked-loop-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Walk', 'unsupported_linked_read')
        emit(root, tool, 'Walk')
        src.write_text(MOVED)
        emit(root, tool, 'main', 'linked_control_move')
        binaries(root, args, PROGRAM, b'0\n3\n2\n0\n3\nnot allowed\n1\n3\n')
        print('passed empty, repeated, failed and false guards without speculative indexing')


if __name__ == '__main__':
    main()
