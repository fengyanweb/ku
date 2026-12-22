#!/usr/bin/env python3
"""Check the borrowed record visitor through both direct unit emission and a detached linked app."""
import argparse
import json
from pathlib import Path
import re
from subprocess import DEVNULL, run as execute
from tempfile import TemporaryDirectory


TYPES = '''struct Ledger {
    total: int
    tag: str
}
struct Row { amount: int }
struct Twin { amount: int }
'''

RELAY = '''import { Ledger, Row } from "./types.ku"
fn Dispatch(s: Ledger, &rows: [Row], &visit: fn(Ledger, &[Row], int, bool, str): Ledger!): Ledger! {
    next = visit(s, rows, 0, true, "fir" + "st")?
    return visit(next, rows, 1, false, "sec" + "ond")
}
fn Relay(s: Ledger, &rows: [Row], &visit: fn(Ledger, &[Row], int, bool, str): Ledger!): Ledger! {
    return Dispatch(s, rows, visit)
}
'''

OPS = '''import { Ledger, Row } from "./types.ku"
fn Accumulate(s: Ledger, &rows: [Row], at: int, adjust: bool, label: str): Ledger! {
    if (s.total < 0) {
        fail { domain:"visitor", code:"reject", message:"visitor-" + "error" }
    }
    total = s.total + rows[at].amount
    if (adjust) { total = total + 1 }
    return ok(Ledger { total:total, tag:label })
}
'''

MAIN = '''import { Ledger, Row } from "./types.ku"
import { Relay } from "./relay.ku"
import { Accumulate } from "./ops.ku"
fn Apply(&rows: [Row], n: int): null! {
    initial = Ledger { total:n, tag:"be" + "gin" }
    result = Relay(initial, rows, Accumulate)?
    println(result.total)
    println(result.tag)
    return ok(null)
}
fn main(): null! {
    rows: [Row] = []
    rows = rows.push(Row { amount:8 })
    rows = rows.push(Row { amount:7 })
    try { Apply(rows, -1)? } catch (issue) { println(issue.message) }
    Apply(rows, 3)?
    println(rows[0].amount)
    return ok(null)
}
'''
EXPECTED = b'visitor-error\n19\nsecond\n8\n'

STABLE = '''struct State { count: int }
struct Value { n: int }
fn Plain(&rows: [Value]): int! {
    return ok(rows[0].n)
}
fn Scoped(a: State, b: Value, append: fn(State, Value, bool): int!): int! {
    return append(a, b, true)
}
'''


def run(root, *args, error=None, seconds=90):
    proc = execute(args, cwd=root, stdin=DEVNULL, capture_output=True, timeout=seconds)
    if error is not None:
        if proc.returncode == 1 and not proc.stdout and ('|' + error + '|').encode() in proc.stderr:
            return None
    elif proc.returncode == 0 and not proc.stderr:
        return proc.stdout
    raise AssertionError((args, proc.returncode, error, proc.stdout[:300], proc.stderr[:500]))


def emit(root, tool, fn, modules, reject=None):
    (root/'modules.txt').write_text(''.join(p + '.ku\n' for p in modules), encoding='utf8')
    return tuple(run(root, tool, op, 'modules.txt', fn, error=reject)
                 for op in ('emit-unit-plan', 'emit-unit'))


def write(root, name, source):
    (root/(name+'.ku')).write_text(source, encoding='utf8')


def direct(root, tool, previous):
    write(root, 'plain', STABLE)
    for fn in ('Plain', 'Scoped'):
        got = emit(root, tool, fn, ('plain',))
        if got != emit(root, previous, fn, ('plain',)):
            raise AssertionError('unrelated plan or C changed for ' + fn)
    write(root, 'types', TYPES)
    write(root, 'relay', RELAY)
    write(root, 'main', MAIN)
    write(root, 'ops', OPS)
    providers = ('relay', 'types')
    emit(root, previous, 'Dispatch', providers, 'linked_callback_type')
    for fn in ('Dispatch', 'Relay'):
        plan, body = emit(root, tool, fn, providers)
        unit = json.loads(plan)
        params = unit['export']['signature']['parameters']
        cb = params[2]
        if unit['mode'] != 'linked-null' or cb['kind'] != 'RecordViewVisitor' or cb['passing'] != 'value':
            raise AssertionError((fn, 'unexpected visitor ABI', cb))
        if [(item['source_path'], item['node']) for item in cb['nominals']] != [
                (p['source_path'], p['node']) for p in params[:2]]:
            raise AssertionError((fn, 'visitor identity order', params))
        state, row = (part['c_type'] for part in cb['nominals'])
        typename = cb['c_type']
        decl = (f'typedef KuBootstrapResult_{state} (*{typename})({state}, const KuArray_{row}*, '
                'int64_t, bool, KuProjectionString);')
        if decl.encode() not in body or b'a2.entry' in body or b'a2.failure' in body:
            raise AssertionError((fn, 'visitor should use the typed direct pointer'))
        if fn == 'Dispatch':
            if body.count(b'if (!a2)') != 2 or len(re.findall(rb'= a2\(', body)) != 2:
                raise AssertionError((fn, 'expected checked unwrapping and a checked tail call'))
    modules = ('main', 'types', 'relay', 'ops')
    plan, body = emit(root, tool, 'Apply', modules)
    needs = json.loads(plan)['dependencies']
    actual = [dep for dep in needs if dep['source_path'] == 'ops.ku' and dep['source_name'] == 'Accumulate']
    if len(actual) != 1 or actual[0]['symbol'].encode() not in body:
        raise AssertionError(('named callback provider missing', needs))
    for source, reason in (
            (OPS.replace('Ledger, Row }', 'Ledger, Twin }').replace('&rows: [Row]', '&rows: [Twin]'),
             'linked_callback_forward'),
            (OPS.replace('&rows: [Row]', 'rows: [Row]'), 'linked_callback_forward'),
            (OPS.replace('label: str', '&label: str'), 'linked_callback_forward'),
            (OPS.split('    if (s.total')[0].replace(': Ledger! {', ': Ledger {') + '    return s\n}\n',
             'linked_dependency_result')):
        write(root, 'ops', source)
        emit(root, tool, 'Apply', modules, reason)
    write(root, 'ops', OPS)
    write(root, 'relay', RELAY.replace('&[Row], int', '[Row], int', 1))
    emit(root, tool, 'Dispatch', providers, 'linked_callback_type')
    write(root, 'relay', RELAY.replace('str): Ledger!', 'str): Row!', 1))
    emit(root, tool, 'Dispatch', providers, 'linked_callback_type')
    write(root, 'relay', RELAY)
    write(root, 'main', MAIN.replace('rows, Accumulate)?', 'rows, Accumulate.clone())?'))
    emit(root, tool, 'Apply', modules, 'linked_callback_forward')
    write(root, 'main', MAIN)


def application(work, args):
    src = work/'app'
    src.mkdir()
    for name, text in (('main', MAIN), ('types', TYPES), ('ops', OPS), ('relay', RELAY)):
        write(src, name, text)
    out = work/'detached'
    out.mkdir()
    entry, driver = src/'main.ku', args.stage/'bin/ku-stage5'
    run(src, args.ku, 'build', '--offline', '--release', entry, '-o', out/'reference')
    run(src, driver, 'check', entry)
    run(src, driver, 'build', entry, '--cc', args.cc, '-o', out/'linked')
    emitted = work/'c'
    run(src, driver, 'emit-c', entry, '-o', emitted)
    providers = sorted(emitted.glob('provider-*/unit.c'))
    if not any(b'visitor signature' in path.read_bytes() for path in providers):
        raise AssertionError('driver did not use the borrowed visitor ABI guard')
    targets = [out/'reference', out/'linked']
    if args.sanitize:
        target = out/'sanitized'
        run(src, args.cc, '-std=c11', '-pedantic-errors', '-O2', '-Wall', '-Wextra', '-Werror',
            '-fsanitize=address,undefined', '-fno-sanitize-recover=all',
            '-I', emitted/'include', *providers, '-o', target)
        targets.append(target)
    src.rename(work/'detached-source')
    for path in targets:
        stdout = run(out, path, seconds=8)
        if stdout != EXPECTED:
            raise AssertionError((path, stdout, EXPECTED))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    parser.add_argument('--core-only', action='store_true', help='emit units only until the Ku launcher has been rebuilt')
    args = parser.parse_args()
    for key in ('stage', 'previous', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    with TemporaryDirectory(prefix='ku-record-visitor-') as scratch:
        work = Path(scratch).resolve()
        units = work/'units'
        units.mkdir()
        direct(units, args.stage/'bin/ku-bootstrap', args.previous)
        if not args.core_only:
            application(work, args)
        print('record visitor: ' + ('direct emission only' if args.core_only else 'emission, C11 ABI and detached execution'))


if __name__ == '__main__':
    main()
