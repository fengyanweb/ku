#!/usr/bin/env python3
"""Compare temporary string call results before cleanup and only on the taken edge."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = '''fn Label(&value:str):str {
    println("read")
    return value.clone() + "-end"
}
fn Consume(value:str):str { return value }
fn Evaluate(&value:str, skip:bool):null! {
    if (Label(value) != "") println("not empty")
    if (skip || Label(value) == "a-end") println("hit")
    if (!skip && Label(value) != "b-end") println("match")
    return ok(null)
}
fn main():null! {
    s = "a" + ""
    Evaluate(s, true)?
    Evaluate(s, false)?
    if (Consume(s) == "a") println("final")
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
    with TemporaryDirectory(prefix='ku-return-comparison-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Evaluate', 'linked_readonly_call')
        emit(root, tool, 'Evaluate')
        src.write_text(PROGRAM.replace('if (Consume(s)', 'if (s == "" || Consume(s)'))
        emit(root, tool, 'main', 'linked_control_move')
        binaries(root, args, PROGRAM, b'read\nnot empty\nhit\nread\nnot empty\nread\nhit\nread\nmatch\nfinal\n')
        print('temporary lifetime, conditional evaluation, owner merge and direct transfer passed')


if __name__ == '__main__':
    main()
