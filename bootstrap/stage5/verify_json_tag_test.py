#!/usr/bin/env python3
"""Verify tagged equality, including mixed types and skipped error branches."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = r'''fn Test(&source: str):null! {
    receipt = json.decode(source.clone())?
    if (receipt["status"]? != "passed" || receipt["ok"]? != true) {
        println("skipped")
        return ok(null)
    }
    if (receipt["ok"]? == true && receipt["status"]? == "passed") println("matched")
    return ok(null)
}
fn main():null! {
    Test("{\"status\":\"passed\",\"ok\":true}")?
    Test("{\"status\":false}")?
    Test("{\"status\":\"passed\",\"ok\":\"true\"}")?
    Test("{\"status\":null}")?
    try { Test("{\"status\":\"passed\"}")? }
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
    with TemporaryDirectory(prefix='ku-json-tag-test-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Test', 'linked_checked_comparison')
        plan, code = emit(root, tool, 'Test')
        assert b'.tag == KU_LJ_STR' in code and b'.tag == KU_LJ_BOOL' in code and plan
        binaries(root, args, PROGRAM, b'matched\nskipped\nskipped\nskipped\nmissing object key: ok\n')
        print('JSON checked string/bool equality, mismatch and lazy failure')


if __name__ == '__main__':
    main()
