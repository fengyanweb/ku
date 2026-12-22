#!/usr/bin/env python3
"""Direct checked field output. PROGRAM and CONTROL copied verbatim from keys04/direct-print.py."""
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
    println(slots.get_or(retained.item.key.text, 0).as_int()?)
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
    println(ids.get_or(key.text, 0).as_int()?)
    return ok(null)
}
'''


SINGLE = CONTROL + '''fn main():null! {
    token = Key { text: "one" + " field" }
    Save(token)?
    return ok(null)
}
'''
MISS = TYPES + '''fn Visit(key:Key):null! {
    values = {}
    values["first"] = 4
    fallback = 37
    println(values.get_or(key.text, fallback).as_int()?)
    values[key.text] = 12
    println(values.get_or(key.text, fallback).as_int()?)
    println(key.text)
    return ok(null)
}
fn main():null! {
    token = Key { text: "空 " + "格" }
    Visit(token)?
    return ok(null)
}
'''

# Stay on the old stage5 object specialization for literal or local keys.
# Other call sites must not be admitted by the source filter.
SHAPE = 'empty object has no fixed layout'
NO_NEW_ENTRY = (
    'println(ids.get_or("a", 0).as_int()?)',
    'raw = "a" println(ids.get_or(raw, 0).as_int()?)',
    'println(ids.get_or(key.text, 0))',
    'println(ids.get_or(key.text, 0).as_str()?)',
    'println(ids.get_or(key.text, 0).as_int()? + 1)',
    'other(ids.get_or(key.text, 0).as_int()?)',
    'n = println(ids.get_or(key.text, 0).as_int()?)',
    'println(ids.get_or(key.text, 0).as_int()?, 2)',
)
REJECTIONS = (
    ('k = key.text\n    println(ids.get_or(key.text, 0).as_int()?)', 'linked_moved_member'),
    ('println(ids.get_or(key.unknown, 0).as_int()?)', 'linked_unknown_field'),
    ('println(ids.get_or(key.text, "s").as_int()?)', 'linked_dictionary_type'),
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--previous', type=Path, required=True, help='keys04 ku-bootstrap')
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    for key in ('stage', 'previous', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    tool = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-field-print-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        for source, name in ((CONTROL, 'Save'), (PROGRAM, 'Use')):
            src.write_text(source, encoding='utf-8')
            emit(root, args.previous, name, SHAPE)
            emit(root, tool, name)
        statement = 'println(ids.get_or(key.text, 0).as_int()?)'
        for example in NO_NEW_ENTRY:
            src.write_text(CONTROL.replace(statement, example), encoding='utf-8')
            for compiler in (args.previous, tool):
                emit(root, compiler, 'Save', SHAPE)
        for example, reason in REJECTIONS:
            src.write_text(CONTROL.replace(statement, example), encoding='utf-8')
            emit(root, tool, 'Save', reason)
        # Ownership moves before dictionary assignment are still rejected too.
        for source, reason in (
            (ACCESS.replace('Use(row:', 'Use(&row:'), 'linked_dictionary_path'),
            (ACCESS.replace('slots = {}', 'item = row.item\n    slots = {}'), 'linked_moved_member'),
            (ACCESS.replace('slots = {}', 'key = row.item.key.text\n    slots = {}'), 'linked_moved_member'),
            (ACCESS.replace('item.key.text]', 'item.key.missing]'), 'linked_unknown_field'),
            (ACCESS.replace('item.key.text]', 'item.key]'), 'linked_dictionary_type'),
        ):
            src.write_text(TYPES + source, encoding='utf-8')
            emit(root, tool, 'Use', reason)
        for name, source, output in (
            ('one', SINGLE, b'1\n'),
            ('nested', PROGRAM, b'6\nabc\n8\n'),
            ('miss', MISS, '37\n12\n空 格\n'.encode()),
        ):
            directory = root / name
            directory.mkdir()
            binaries(directory, args, source, output)
        print('direct one-field and nested reads, fallback and replacement, preserved rejections')


if __name__ == '__main__':
    main()
