#!/usr/bin/env python3
"""Protect receiver comparisons while retaining owner transfer for ordinary calls."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
from verify_finally_call import binaries
from verify_int_iteration import emit
from verify_owned_comparison import PROGRAM as OWNED

READ = '''fn Filter(&lines:[str]):null! {
    for i in lines.len() {
        if (lines[i].trim() != "") println(i)
        if (lines[i].lower() == "other") println("matched")
    }
    return ok(null)
}
fn main():null! {
    rows = ["  ", "OTHER", "item"]
    Filter(rows)?
    return ok(null)
}
'''


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('stage', type=Path)
    ap.add_argument('--previous', type=Path, required=True)
    ap.add_argument('--ku', type=Path, required=True)
    ap.add_argument('--cc', default='clang')
    ap.add_argument('--sanitize', action='store_true')
    args = ap.parse_args()
    for key in ('stage', 'previous', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    tool = args.stage / 'bin/ku-bootstrap'
    for source, name, expected in [
        (READ, 'Filter', b'1\nmatched\n2\n'),
        (OWNED, 'Evaluate', b'read\nnot empty\nhit\nread\nnot empty\nread\nhit\nread\nmatch\nfinal\n')
    ]:
        with TemporaryDirectory(prefix='ku-guard-') as td:
            root = Path(td)
            (root / 'modules.txt').write_bytes(b'main.ku\n')
            (root / 'main.ku').write_text(source)
            old = emit(root, args.previous, name)
            new = emit(root, tool, name)
            if name == 'Filter':
                if b'const bool predicate' in new[1] or new == old:
                    raise AssertionError('unexpected owner snapshot on readonly comparison')
            elif new != old:
                raise AssertionError('changed owned callback comparison')
            binaries(root, args, source, expected)
            print(name, 'ok')


if __name__ == '__main__':
    main()
