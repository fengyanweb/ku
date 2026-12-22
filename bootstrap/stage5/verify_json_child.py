#!/usr/bin/env python3
"""Verify independent ownership and checked errors for local JSON subtrees."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = r'''fn Check(&raw:str):null! {
    root = json.decode(raw.clone())?
    part = root["section"]?
    println(part["value"]?.as_int()?)
    println(root["section"]?["value"]?.as_int()?)
    return ok(null)
}
fn main():null! {
    Check("{\"section\":{\"value\":7}}")?
    try { Check("{}")? }
    catch (issue) { println(issue.message) }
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
    with TemporaryDirectory(prefix='ku-json-child-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Check', 'unsupported_linked_try')
        plan,code = emit(root, tool, 'Check')
        assert b'ku_lj_value_get_result(' in code and plan
        src.write_text(PROGRAM.replace('root = json.decode(raw.clone())?', 'root = raw.clone()'))
        emit(root, tool, 'Check', 'unsupported_linked_try')
        src.write_text(PROGRAM.replace('part = root["section"]?', 'part = root[true]?'))
        emit(root, tool, 'Check', 'linked_json_input')
        # A variable named like a method must stay an index receiver.
        src.write_text(PROGRAM.replace("root", "as_str").replace('as_str["section"]?', 'as_str[as_str]?'))
        emit(root, tool, 'Check', 'linked_json_input')
        binaries(root, args, PROGRAM, b'7\n7\nmissing object key: section\n')
        print('checked JSON child drop, parent reuse, missing entry, invalid key and receiver')


if __name__ == '__main__':
    main()
