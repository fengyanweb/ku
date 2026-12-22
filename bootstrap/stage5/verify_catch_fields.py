#!/usr/bin/env python3
"""Move independent strings from a caught error and reject subsequent aliasing."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_dictionary_logic import invoke
from verify_int_iteration import emit

PROGRAM = '''fn Stop(bad:bool):null! {
    if (bad) fail "bad " + "path"
    return ok(null)
}
fn Take(bad:bool):null! {
    try { Stop(bad)? }
    catch (issue) {
        msg = issue.message
        println(msg)
        println(issue.code)
    }
    return ok(null)
}
fn main():null! {
    Take(true)?
    Take(false)?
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
    with TemporaryDirectory(prefix='ku-error-field-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Take', 'linked_view_escape')
        _, code = emit(root, tool, 'Take')
        if code.count(b'.message = (KuProjectionString){0};') != 1:
            raise AssertionError('move must clear the source field exactly once')
        for use in ('println(issue.message)', 'fail issue', 'println(issue.message.clone())'):
            src.write_text(PROGRAM.replace('println(issue.code)', use))
            invoke(root, args.ku, 'check', src, reject=True)
            invoke(root, args.stage / 'bin/ku-stage5', 'check', src, reject=True)
            output = root / 'invalid'
            invoke(root, args.stage / 'bin/ku-stage5', 'build', src, '-o', output, reject=True)
            if output.exists():
                raise AssertionError('partially moved value produced a binary')
        binaries(root, args, PROGRAM, b'bad path\nfail\n')
        print('passed caught field transfer, sibling read, cleanup and three invalid reuses')


if __name__ == '__main__':
    main()
