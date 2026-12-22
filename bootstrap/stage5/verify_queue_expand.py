#!/usr/bin/env python3
"""Check guarded queue growth, including dispatch through disjoint branches."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries
from verify_int_iteration import emit


PROGRAM = '''struct Job { label: str }
fn Expand(over: bool): null! {
    queue = [Job { label: "ro" + "ot" }]
    index = 0
    while (index < queue.len()) {
        if (index < 2 || over) {
            deps = [Job { label: "first" }, Job { label: "second" }, Job { label: "third" }]
            for dep in deps {
                if (queue.len() >= 8) fail "limit"
                if (dep.label == "first") {
                    entry = Job { label: "app" + "le" }
                    queue = queue.push(entry)
                } else {
                    if (dep.label == "second") {
                        queue = queue.push(dep.clone())
                    } else {
                        entry = Job { label: "ba" + "nana" }
                        queue = queue.push(entry)
                    }
                }
            }
        }
        println(queue[index].label)
        index += 1
    }
    println(index)
    return ok(null)
}
fn Sum(): null! {
    work: [int] = []
    work = work.push(2)
    pos = 0
    while (pos < work.len()) {
        number = work[pos]
        if (number > 0) {
            if (work.len() >= 3) fail "overflow"
            work = work.push(number - 1)
        }
        println(number)
        pos = pos + 1
    }
    return ok(null)
}
fn main(): null! {
    Expand(false)?
    try { Expand(true)? } catch (issue) { println(issue.message) }
    Sum()?
    return ok(null)
}
'''
EXPECTED = (b'root\napple\nsecond\nbanana\napple\nsecond\nbanana\n7\n'
            b'root\napple\nlimit\n2\n1\n0\n')

STABLE = '''fn Count(): null! {
    xs: [int] = []
    xs = xs.push(3)
    pos = 0
    while (pos < xs.len()) { println(xs[pos]) pos += 1 }
    return ok(null)
}
'''

CAP = 'if (q.len() >= 5) fail "limit"'
PUSH = 'q = q.push(2)'
# Emitter-only tests. Never run an unproved loop, even on unexpected success.
UNPROVED = {
    'uncapped': PUSH,
    'inverted-limit': CAP.replace('>=', '<') + ' ' + PUSH,
    'other-length': CAP.replace('q.len()', 'other.len()') + ' ' + PUSH,
    'moving-limit': CAP.replace('5', 'i + 5') + ' ' + PUSH,
    'late-limit': PUSH + ' ' + CAP,
    'non-terminal': CAP.replace('fail "limit"', 'println(i)') + ' ' + PUSH,
    'conditional-limit': 'if (i == 0) { ' + CAP + ' } ' + PUSH,
    'opposite-arm': 'if (i == 0) { ' + CAP + ' } else { ' + PUSH + ' }',
    'inner-loop': CAP + ' for j in 2 { ' + PUSH + ' }',
    'double-write': CAP + ' if (i == 0) { ' + PUSH + ' ' + PUSH + ' }',
    'wrong-owner': CAP + ' q = other.push(2)',
    'replacement': CAP + ' q = other.clone()',
    'no-progress': 'if (i == 0) continue ' + CAP + ' ' + PUSH,
    'dirty-cursor': 'i = 0 ' + CAP + ' ' + PUSH,
}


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
    with TemporaryDirectory(prefix='ku-queue-expand-') as folder:
        root = Path(folder).resolve()
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(STABLE, encoding='utf-8')
        if emit(root, args.previous, 'Count') != emit(root, tool, 'Count'):
            raise AssertionError('existing counted loop plan or C changed')
        src.write_text(PROGRAM, encoding='utf-8')
        for fn in ('Expand', 'Sum'):
            emit(root, args.previous, fn, 'linked_loop_bound_write')
            emit(root, tool, fn)
        for name, body in UNPROVED.items():
            src.write_text('fn Trial():null! {\n    q:[int] = []\n    other:[int] = []\n'
                           '    q = q.push(1)\n    i = 0\n    while (i < q.len()) { '
                           + body + '\n        i += 1\n    }\n    return ok(null)\n}\n', encoding='utf-8')
            reason = 'linked_loop_cursor_write' if name == 'dirty-cursor' else 'linked_loop_bound_write'
            try:
                emit(root, tool, 'Trial', reason)
            except AssertionError as err:
                raise AssertionError(name) from err
        binaries(root, args, PROGRAM, EXPECTED)
        print('checked queue growth, branch-local append, cap, nested owner cleanup, exact stable C, '
              f'{len(UNPROVED)} unproved paths rejected')


if __name__ == '__main__':
    main()
