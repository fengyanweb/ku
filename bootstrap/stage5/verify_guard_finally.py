#!/usr/bin/env python3
"""Compare checked cleanup in ordinary branches with Stage0, including both error edges."""
import argparse
from pathlib import Path
import tempfile

from verify_finally_call import binaries, units


PROGRAM = '''fn Visit(&work: str, bad: bool): null! {
    println(work)
    if (bad) { fail "body-" + "error" }
    return ok(null)
}
fn Clean(work: str, bad: bool): null! {
    println(work)
    if (bad) { fail "cleanup-" + "error" }
    return ok(null)
}
fn Guard(selected: bool, bad: bool, replaced: bool): null! {
    if (selected) {
        work = "dir-" + "A"
        try { Visit(work, bad)? } finally { Clean(work, replaced)? }
        return ok(null)
    }
    println("skipped")
    return ok(null)
}
fn Otherwise(skipped: bool, bad: bool, replaced: bool): str! {
    if (skipped) {
        return ok("early")
    } else {
        work = "dir-" + "B"
        try { Visit(work, bad)?; return ok("saved-" + "result") }
        finally { Clean(work, replaced)? }
    }
}
fn Nested(selected: bool, bad: bool, replaced: bool): null! {
    if (selected) {
        if (bad) {
            work = "dir-" + "C"
            try { Visit(work, false)? } finally { Clean(work, replaced)? }
        }
    }
    println("after")
    return ok(null)
}
fn Observe(selected: bool, bad: bool, replaced: bool): null! {
    try { Guard(selected, bad, replaced)? }
    catch (problem) { println(problem.message) }
    try { println(Otherwise(selected, bad, replaced)?) }
    catch (other) { println(other.message) }
    try { Nested(selected, bad, replaced)? }
    catch (last) { println(last.message) }
    return ok(null)
}
fn main(): null! {
    Observe(false, false, false)?
    Observe(false, false, true)?
    Observe(false, true, false)?
    Observe(false, true, true)?
    Observe(true, false, false)?
    Observe(true, false, true)?
    Observe(true, true, false)?
    Observe(true, true, true)?
    return ok(null)
}
'''
EXPECTED = (
    b'skipped\ndir-B\ndir-B\nsaved-result\nafter\n'
    b'skipped\ndir-B\ndir-B\ncleanup-error\nafter\n'
    b'skipped\ndir-B\ndir-B\nbody-error\nafter\n'
    b'skipped\ndir-B\ndir-B\ncleanup-error\nafter\n'
    b'dir-A\ndir-A\nearly\nafter\n'
    b'dir-A\ndir-A\ncleanup-error\nearly\nafter\n'
    b'dir-A\ndir-A\nbody-error\nearly\ndir-C\ndir-C\nafter\n'
    b'dir-A\ndir-A\ncleanup-error\nearly\ndir-C\ndir-C\ncleanup-error\n'
)
BAD = {
    'active-handler': (
        'try { if (read) { try { Visit(text,false)? } finally { println("done") } } } '
        'catch (err) { println(err.message) } return ok("x")', 'unsupported_linked_finally'),
    'loop': (
        'for i in 2 { if (read) { try { Visit(text,false)? } finally { println("done") } } } '
        'return ok("x")', 'unsupported_linked_finally'),
    'protected-move': (
        'if (read) { try { return ok(text) } finally { println("done") } } return ok("x")',
        'linked_control_move'),
    'cleanup-return': (
        'if (read) { try { return ok("x") } finally { return ok("y") } } return ok("x")',
        'unsupported_linked_finally_cleanup'),
    'dead-after': (
        'if (read) { try { println(text) } finally { Clean(text, false)? } println(text) } return ok("x")',
        'unavailable_linked_binding'),
}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('core', type=Path)
    p.add_argument('--previous', type=Path, required=True)
    p.add_argument('--stage', type=Path)
    p.add_argument('--ku', type=Path)
    p.add_argument('--cc', default='cc')
    p.add_argument('--sanitize', action='store_true')
    args = p.parse_args()
    if bool(args.stage) != bool(args.ku) or (args.sanitize and not args.stage):
        p.error('provide --stage and --ku together for binary checks')
    for arg in ('core', 'previous', 'stage', 'ku'):
        if getattr(args, arg):
            setattr(args, arg, getattr(args, arg).resolve(strict=True))
    if args.stage and args.core.read_bytes() != (args.stage / 'bin/ku-bootstrap').read_bytes():
        p.error('different compiler identities')
    with tempfile.TemporaryDirectory(prefix='ku-guard-finally-') as tmp:
        root = Path(tmp).resolve()
        for fn in ('Guard', 'Otherwise', 'Nested'):
            units(root, args.previous, PROGRAM, fn, 'unsupported_linked_finally')
            units(root, args.core, PROGRAM, fn)
            print(fn, 'emitted', flush=True)
        prefix = PROGRAM[:PROGRAM.index('fn Guard')] + 'fn Bad(read: bool, text: str): str! {\n'
        for name, (body, error) in BAD.items():
            units(root, args.core, prefix + body + '\n}\n', 'Bad', error)
            print(name, 'rejected', flush=True)
        if args.stage:
            binaries(root, args, PROGRAM, EXPECTED)
            print('8 differential branch combinations passed', flush=True)


if __name__ == '__main__':
    main()
