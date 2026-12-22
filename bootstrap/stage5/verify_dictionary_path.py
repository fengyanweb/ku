#!/usr/bin/env python3
"""Exercise map key paths independently of the compiler source that needs them."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries
from verify_int_iteration import emit

TYPES = '''struct Key { text: str }
struct Item { key: Key }
struct Row { item: Item }
'''
ACCESS = '''fn Use(row:Row):null! {
    slots = {}
    slots[row.item.key.text] = 6
    first = slots.get_or(row.item.key.text, 0).as_int()?
    println(first)
    slots[row.item.key.text] = 8
    println(row.item.key.text)
    retained = row
    next = slots.get_or(retained.item.key.text, 0).as_int()?
    println(next)
    return ok(null)
}
'''
PROGRAM = TYPES + ACCESS + '''fn main():null! {
    key = Key { text: "ab" + "c" }
    item = Item { key: key }
    row = Row { item: item }
    Use(row)?
    return ok(null)
}
'''
CONTROL = TYPES + '''fn Save(key:Key):null! {
    ids = {}
    ids[key.text] = 1
    next = ids.get_or(key.text, 0).as_int()?
    println(next)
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
    with TemporaryDirectory(prefix='ku-key-path-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(CONTROL)
        if emit(root, args.previous, 'Save') != emit(root, tool, 'Save'):
            raise AssertionError('changed one-field access')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Use', 'linked_dictionary_operand')
        emit(root, tool, 'Use')
        for source, error in [
            (ACCESS.replace('Use(row:', 'Use(&row:'), 'linked_dictionary_path'),
            (ACCESS.replace('slots = {}', 'item = row.item\n    slots = {}'), 'linked_moved_member'),
            (ACCESS.replace('slots = {}', 'key = row.item.key.text\n    slots = {}'), 'linked_moved_member'),
            (ACCESS.replace('item.key.text]', 'item.key.missing]'), 'linked_unknown_field'),
            (ACCESS.replace('item.key.text]', 'item.key]'), 'linked_dictionary_type'),
        ]:
            src.write_text(TYPES + source)
            emit(root, tool, 'Use', error)
        binaries(root, args, PROGRAM, b'6\nabc\n8\n')
        print('map insert, replace, lookup, owner transfer, single field app and invalid paths passed')


if __name__ == '__main__':
    main()
