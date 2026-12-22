#!/usr/bin/env python3
"""Reading a map key must not consume a field or resurrect a moved value."""
import argparse
from pathlib import Path
import tempfile
from verify_linked_dict import check

HEADER = '''struct Entry {key:str value:int}
fn main():null! {
    row=Entry {key:"标识",value:9}
    counts={}
'''
OPERATIONS = '''    counts[row.key]=9
    if(counts.get_or(row.key,0).as_int()?==9){println(row.key)}
    saved=row.key
    println(saved)
    if(counts.get_or(saved,0)==9){println(row.value)}
    return ok(null)
}
'''
CASES = {
    'observe': (HEADER + OPERATIONS, '标识\n标识\n9\n'.encode()),
    'moved-read': (HEADER + OPERATIONS.replace('get_or(saved,', 'get_or(row.key,'), None),
    'moved-write': (HEADER + OPERATIONS.replace('counts[row.key]=9', 'k=row.key counts[row.key]=9 println(k)'), None),
    'bad-field-type': (HEADER + OPERATIONS.replace('counts[row.key]', 'counts[row.value]'), None),
}

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    for label, (entry, expected) in CASES.items():
        with tempfile.TemporaryDirectory() as root:
            check(Path(root).resolve(), args.stage.resolve() / 'bin/ku-stage5',
                  args.ku.resolve(), args.cc, label, entry, None, expected)
        print('passed', label)
