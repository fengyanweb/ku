#!/usr/bin/env python3
"""Check that only unconditional growth of the tested string selects this loop."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries
from verify_int_iteration import emit

PREFIX = '''fn Prefix(number:int):str {
    word = str(number)
    while (word.len() < 5) { word = "a" + word }
    return word
}
'''
PROGRAM = PREFIX + '''fn Suffix():str {
    word = ""
    while (word.len() < 3) { word = word + "X" }
    return word
}
fn main():null! {
    println(Prefix(0))
    println(Prefix(10))
    println(Prefix(12345))
    println(Prefix(123456))
    println(Suffix())
    return ok(null)
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    for key in ('previous', 'stage', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    compiler = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory() as d:
        root = Path(d)
        (root/'modules.txt').write_bytes(b'main.ku\n')
        src = root/'main.ku'
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Prefix', 'unsupported_linked_loop')
        emit(root, compiler, 'Prefix')
        emit(root, compiler, 'Suffix')
        for rhs in ['"" + word', 'word + ""', '"x"', '"a" + "b"', 'word', 'word + word']:
            src.write_text(PREFIX.replace('"a" + word', rhs))
            emit(root, compiler, 'Prefix', 'unsupported_linked_loop')
        for part in ['other = "x" + word', 'word = word + "a" word = ""',
                     'if (number > 0) word = word + "a"']:
            src.write_text(PREFIX.replace('word = "a" + word', part))
            emit(root, compiler, 'Prefix', 'unsupported_linked_loop')
        binaries(root, args, PROGRAM, b'aaaa0\naaa10\n12345\n123456\nXXX\n')
        print('prefix, suffix, zero iterations and nine non-progress guards verified')


if __name__ == '__main__':
    main()
