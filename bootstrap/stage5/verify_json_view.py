#!/usr/bin/env python3
"""Pass a checked JSON owner by view through dependent Ku providers."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = r'''fn Label(&value: KuValue):str! {
    return json.encode(value)
}
fn Forward(&other: KuValue):str! {
    return Label(other)
}
fn Show(&row: KuValue):null! {
    text = json.stringify(row)?
    println(text)
    return ok(null)
}
fn main():null! {
    row = json.decode("{\"name\":\"cat\",\"a\":[true,null,1]}")?
    println(Forward(row)?)
    Show(row)?
    println(row["name"]?.as_str()?)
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
    with TemporaryDirectory(prefix='ku-json-view-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Label', 'linked_entry_view')
        for name in ('Label','Forward','Show'):
            plan, code = emit(root, tool, name)
            assert b'const KuLJValue*' in plan and b'#include "linked_json.h"' in code
            assert b'ku_lj_value_drop(&a0)' not in code
        src.write_text(PROGRAM.replace('Show(row)?', 'Show("wrong")?'))
        emit(root, tool, 'main', 'linked_argument_type')
        # Stage 0 disallows consuming field operations through a view.
        src.write_text(PROGRAM.replace('return json.encode(value)', 'return ok(value["name"]?.as_str()?)'))
        emit(root, tool, 'Label', 'linked_borrowed_lookup')
        from verify_finally_call import run
        run(root, args.ku, 'build', '--offline', '--release', src, '-o', root/'invalid',
            rejected='borrowed operation is not supported')
        line = b'{"a":[true,null,1],"name":"cat"}\n'
        binaries(root, args, PROGRAM, line * 2 + b'cat\n')
        print('forwarded JSON view, source reuse, borrow rejection and wrong argument')


if __name__ == '__main__':
    main()
