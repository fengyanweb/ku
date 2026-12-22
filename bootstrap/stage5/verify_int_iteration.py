#!/usr/bin/env python3
"""Compare fresh integer iteration with the original owner and borrow rules."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries, run


PROGRAM = '''fn Show(&items: [int]): null! {
    for item in items.clone() {
        if (item == 2) continue
        println(item)
        if (item == 3) break
    }
    println(items.len())
    return ok(null)
}
fn main(): null! {
    items: [int] = []
    Show(items)?
    for i in 4 { items = items.push(i + 1) }
    Show(items)?
    for n in items.clone() {
        items = items.push(n)
    }
    println(items.len())
    println(items[7])
    return ok(null)
}
'''
STABLE = '''fn main(): null! {
    items: [int] = []
    items = items.push(7)
    for n in items { println(n) }
    return ok(null)
}
'''


def emit(root, tool, name, reject=None):
    return tuple(run(root, tool, mode, 'modules.txt', name, rejected=reject)
                 for mode in ('emit-unit-plan', 'emit-unit'))


def exercise(opts, root):
    (root / 'modules.txt').write_bytes(b'main.ku\n')
    app = root / 'main.ku'
    app.write_text(STABLE, encoding='utf8')
    if emit(root, opts.core, 'main') != emit(root, opts.previous, 'main'):
        raise AssertionError('named integer array changed')
    app.write_text(PROGRAM, encoding='utf8')
    for name in ('Show', 'main'):
        emit(root, opts.previous, name, 'linked_record_for_source')
        plan, code = emit(root, opts.core, name)
        if code.count(b'= ku_linked_int_snapshot(') != 1 or b'KU_INT_SNAPSHOT_OOM' not in code:
            raise AssertionError((name, 'missing or repeated explicit snapshot'))
    for old, new, reason in [
        ('in items.clone()', 'in items', 'linked_int_for_borrowed'),
        ('for item in', 'for items in', 'linked_record_for_scope'),
    ]:
        app.write_text(PROGRAM.replace(old, new, 1), encoding='utf8')
        emit(root, opts.core, 'Show', reason)
    binaries(root, opts, PROGRAM, b'0\n1\n3\n4\n8\n4\n')
    print('named owner unchanged, cloned view and owner snapshot once, borrowed and shadow rejected')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    for field in ('stage', 'previous', 'ku'):
        setattr(args, field, getattr(args, field).resolve(strict=True))
    args.core = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-int-loop-') as work:
        exercise(args, Path(work).resolve())
