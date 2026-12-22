"""Run with the same --stage equivalents and helper PYTHONPATH as verify_json_assign."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_int_iteration import emit
from verify_finally_call import binaries


PROGRAM = '''struct Job {
    title: str
}
fn Walk():null! {
    queue: [int] = []
    row = 0
    child = 0
    built = 0
    while (queue.len() == 0 || row < queue.len()) {
        if (queue.len() != 0 && child >= 2) {
            row += 1
            child = 0
            continue
        }
        if (queue.len() != 0) {
            amount = queue[row]
            child += 1
            if (child > 1) {
                println(amount)
                continue
            }
            if (amount > 1) {
                queue = queue.push(amount - 1)
                continue
            }
        }
        built += 1
        if (built == 1) queue = queue.push(3)
    }
    println(row)
    println(built)
    return ok(null)
}
fn Records(abort:bool):null! {
    jobs: [Job] = []
    index = 0
    while (jobs.len() == 0 || index < jobs.len()) {
        if (jobs.len() == 0) {
            entry = Job { title: "fi" + "rst" }
            jobs = jobs.push(entry)
            continue
        }
        snapshot = jobs[index].title.clone()
        index = index + 1
        if (abort) fail "stop"
        println(snapshot)
        if (index == 1) {
            next = Job { title: "sec" + "ond" }
            jobs = jobs.push(next)
        }
    }
    return ok(null)
}
fn main():null! {
    Walk()?
    try { Records(true)? } catch(problem) { println(problem.message) }
    Records(false)?
    return ok(null)
}
'''
EXPECTED = b'3\n2\n1\n3\n2\nstop\nfirst\nsecond\n'

STABLE = '''fn Count(n:int):null! {
    i = 0
    while (i < n) { println(i) i = i + 1 }
    return ok(null)
}
fn Again():null! {
    run = true
    while (run) { run = false }
    return ok(null)
}
'''

# These are lowering-only checks. Never run any of these loops, even if the
# compiler wrongly emits them. The compiler must fail closed on unproved paths.
UNPROVED = {
    'empty-back-edge': 'if (p == 1) { println(p) continue } q = q.push(1) p += 1',
    'opposite-arm': 'if (p == 0) { p += 1 } else { println(p) continue } q = q.push(1)',
    'nested-step': 'if (p == 0) { if (p == 1) p += 1 continue } q = q.push(1)',
    'conditional-fallthrough': 'if (q.len() == 0) q = q.push(1) if (p > 0) p += 1',
    'cursor-reset': 'q = q.push(1) p += 1 p = 0',
    'zero-step': 'if (q.len() == 0) q = q.push(1) p += 0',
    'counter-reset': 'if (p == 0) { visits += 1 visits = 0 continue } q = q.push(1) p += 1',
    'unrelated-push': 'q = other.push(1) p += 1',
    'replace-queue': 'q = q.push(1) q = other.clone() p += 1',
    'unrelated-size': 'q = q.push(1) p += 1',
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
    with TemporaryDirectory(prefix='ku-growing-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(STABLE, encoding='utf-8')
        for fn in ('Count', 'Again'):
            old = emit(root, args.previous, fn)
            if emit(root, tool, fn) != old:
                raise AssertionError(f'{fn}: old plan/C changed')
        src.write_text(PROGRAM, encoding='utf-8')
        for fn in ('Walk', 'Records'):
            emit(root, args.previous, fn, 'unsupported_linked_loop')
            emit(root, tool, fn)
        for name, body in UNPROVED.items():
            rhs = 'other' if name == 'unrelated-size' else 'q'
            src.write_text('fn Trial():null! {\n    q:[int] = []\n    other:[int] = []\n'
                           '    p = 0\n    visits = 0\n    while (q.len() == 0 || p < '
                           + rhs + '.len()) { ' + body + ' }\n    return ok(null)\n}\n', encoding='utf-8')
            emit(root, tool, 'Trial', 'unsupported_linked_loop')
        binaries(root, args, PROGRAM, EXPECTED)
        print('growing queues, nested continue, resets, record drops, exact static plan/C, '
              f'{len(UNPROVED)} unproved paths rejected')


if __name__ == '__main__':
    main()
