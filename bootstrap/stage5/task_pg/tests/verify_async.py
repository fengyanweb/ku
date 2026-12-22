"""Run nine isolated PG handler cases and four driver deadline cases with Clang.

Supply a built async-emit, matching ku-flow, the original http_pg_async.ku,
the rebuilt runtime, a libpq file and a new output directory. The external
driver deliberately has no blocking pool. No listener or database is needed.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import prepare as pg

# Review these together when the example, declarations or emitted ABI change.
SOURCE = '852b427de933e872fdf0dea88aefd31d584e8317bab0b8ee9f222035cd16fb24'
DECLARED = '572cb8e2ac115c3474fba65cf7ed876a3ca5af41abdbe4acc765e905e22a2528'
GENERATED = 'a4c42520b6dc0cda6dba025100f301ca25d8176bd6a9b3357d9794b00d9ed2f4'
FIXTURES = {
    'task_test.c.in': '478a17c79fac38279feb1db70758c6603916b00681735dae45377efea69bb7e0',
    'timeout.c.in': '3be6568cc4215eb0cceb344eb300ba24fe29226647900915c11f68613b51153a',
}


def invoke(root, label, command, timeout):
    env = dict(HOME=str(root), TMPDIR=str(root), PATH=os.defpath, LC_ALL='C')
    run = subprocess.run(command, cwd=root, env=env, stdin=subprocess.DEVNULL,
                         capture_output=True, timeout=timeout)
    (root / (label + '.stderr')).write_bytes(run.stderr)
    pg.need(not run.returncode and not run.stderr,
            (label, run.returncode, run.stderr[:1800], run.stdout[:220]))
    return run.stdout


def declarations(ir):
    pg.need(pg.sha(ir) == DECLARED, 'different ku-flow declarations')
    rows = [json.loads(line) for line in ir.splitlines()]
    pg.need(rows and rows[-1]['kind'] == 'Program' and len(rows) <= 2048, 'invalid declaration tree')
    # Edges must point backwards. Track awaits in one pass, without recursing.
    awaits = set()
    functions = []
    for i, row in enumerate(rows, 1):
        pg.need(row['id'] == i, 'unstable operation numbering')
        edges = [n for group in [row['args'], *row['regions']] for n in group]
        pg.need(all(type(n) is int and 0 < n < i for n in edges), ('invalid operand', i))
        if row['kind'] == 'Await' or awaits.intersection(edges):
            awaits.add(i)
        if row['kind'] == 'AsyncFunction':
            # ProductTree indexes declarations from zero. The Task ABI uses
            # the ordinal within the ordered list of asynchronous functions.
            functions.append(i - 1)
    pg.need(len(functions) == 3, 'expected one child and two handlers')
    return functions, awaits


def inspect(code, functions, awaits):
    handlers = [i for i in functions if re.search(r'\bku_stage_pg_start_' + str(i) + r'\(', code)]
    pg.need(len(handlers) == 2, 'missing PG handlers')
    post, = [i for i in handlers if i + 1 in awaits]
    get, = [i for i in handlers if i != post]
    for i in handlers:
        for prefix in ('ku_stage_pg_block_step_', 'ku_stage_pg_end_'):
            pg.need(code.count(prefix + str(i) + '(') == 2, ('missing handler handoff', i, prefix))
    for ordinal in range(len(functions)):
        name = 'ku_task_' + str(ordinal)
        pg.need('control->operations.resume!=' + name + '_resume' in code and
                'control->operations.take_payload!=' + name + '_take_payload' in code,
                ('dispatch mismatch', name))
    pg.need('ku_task_host_await(h,&w->child,out)' in code and
            'ku_task_pg_capture_move(arg_1)' in code and 'ku_task_blocking_discard(' in code,
            'task lifecycle')
    pg.need(not re.search(r'@[A-Z_]+@|pg\.c\.c|/Users/|\bmain\s*\(', code),
            'expected an isolated handler translation')
    pg.need('KuTaskDriverCleanupReceiptV1 receipts[1];' in code and
            code.count('&instance->receipts[0]') == 1, 'expected one child owner handoff')
    return dict(POST=post, GET=get, INDEX=functions.index(post), RECEIPT='p->receipts[0]')


def harness(code, active, names, fixtures):
    # Anchor only functions enabled by this SDK. Keep -Wunused-function active.
    declared = set(re.findall(r'^static (?:inline )?\w+ (ku_\w+)\(', code, re.M))
    refs = sorted(declared.intersection(re.findall(r'\b(ku_\w+)\s*\(', active)))
    ordinary = fixtures['task_test.c.in'].decode()
    pg.need(refs and ordinary.count('/*REFERENCES*/') == 1 and
            ordinary.count('int main(void) {') == 1, 'unexpected ordinary fixture layout')
    ordinary = ordinary.replace('/*REFERENCES*/', '\n    '.join('(void)&' + s + ';' for s in refs))
    ordinary = ordinary.replace('int main(void) {', 'static int pg_ordinary_tests(void) {')
    body = ordinary + '\n' + fixtures['timeout.c.in'].decode()
    for key, value in names.items():
        body = body.replace('@' + key + '@', str(value))
    pg.need('@' not in body, 'unbound fixture marker')
    return body.encode()


def inputs(args):
    tools = dict(emit=args.emitter, flow=args.flow, compiler=args.cc, lib=args.libpq)
    for name, path in tools.items():
        pg.need(path.is_file() and (name == 'lib' or os.access(path, os.X_OK)), ('invalid tool', path))
    pins = {name: pg.sha(pg.checked(path)) for name, path in tools.items()}
    source = pg.checked(args.source, SOURCE)
    fixtures = {name: pg.checked(HERE / name, pin) for name, pin in FIXTURES.items()}
    return pins, source, fixtures, pg.runtime_manifest(args.runtime)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ('emitter', 'flow', 'source', 'runtime', 'libpq', 'cc'):
        cli.add_argument('--' + key, type=lambda s: Path(s).resolve(strict=True), required=True)
    cli.add_argument('--out', type=Path, required=True, help='new directory outside task_pg and the SDK')
    args = cli.parse_args()
    root = args.out.parent.resolve(strict=True) / args.out.name
    pg.fresh(root)
    pg.need(args.runtime not in root.parents and
            (not (HERE.parent / 'project.json').exists() or HERE.parent not in root.parents),
            'keep test output outside task_pg and the SDK')
    pins, source, fixtures, manifest = inputs(args)
    pg.save(root, {'mode': b'declared', 'module.ku': source})
    runtime = root / 'runtime'
    pg.save(runtime, pg.tree(args.runtime))
    pg.need(pg.runtime_manifest(runtime) == manifest, 'SDK copy changed')

    ir = invoke(root, 'flow', [args.flow], 60)
    pg.checked(root / 'module.ku', SOURCE)
    functions, awaits = declarations(ir)
    (root / 'declared.ir').write_bytes(ir)
    generated = invoke(root, 'generated', [args.emitter], 90)
    pg.need(generated and generated == invoke(root, 'repeat', [args.emitter], 90),
            'non-deterministic output')
    pg.need(pg.sha(generated) == GENERATED, ('unexpected async C', pg.sha(generated)))
    (root / 'generated.inc').write_bytes(generated)
    code = generated.decode()
    names = inspect(code, functions, awaits)

    flags = [args.cc, '-std=c11', '-O2', '-pthread', '-Wall', '-Wextra', '-Werror',
             '-pedantic-errors', '-isystem', runtime, '-fsanitize=address,undefined']
    active = invoke(root, 'preprocess', flags + ['-E', '-P', '-x', 'c', 'generated.inc'], 60)
    test = harness(code, active.decode(), names, fixtures)
    (root / 'test.c').write_bytes(test)
    flags += ['-UNDEBUG', '-fsanitize-address-outline-instrumentation',
              '-fno-omit-frame-pointer', '-fno-sanitize-recover=all']
    exe = root / 'test'
    pg.need(not invoke(root, 'link', flags + ['test.c', args.libpq, '-lm', '-o', exe], 160),
            'unexpected linker output')
    binary = pg.sha(pg.checked(exe))
    pg.need(not invoke(root, 'execute', [exe], 15), 'unexpected test output')

    pg.need(inputs(args) == (pins, source, fixtures, manifest), 'test inputs changed')
    pg.need(pg.runtime_manifest(runtime) == manifest, 'staged SDK changed')
    pg.need(pg.checked(root / 'mode') == b'declared', 'flow mode changed')
    for name, pin in [('module.ku', SOURCE), ('declared.ir', DECLARED), ('generated.inc', GENERATED),
                      ('test.c', pg.sha(test)), ('test', binary)]:
        pg.checked(root / name, pin)
    receipt = dict(pins, app=SOURCE, ir=DECLARED, seal=pg.RUNTIME, fixtures=FIXTURES,
                   generated=GENERATED, names=names, harness=pg.sha(test), test=binary, ordinary=9,
                   deadline=['expired at arm', 'tightening', 'prior ACK', 'timed-out hosted child'],
                   sanitized=True, database=False, network=False, service=False)
    with (root / 'receipt.json').open('x') as stream:
        json.dump(receipt, stream, sort_keys=True, indent=2)
        stream.write('\n')
    print('pass 9 handler and 4 deadline cases with ASan and UBSan', root / 'receipt.json')


if __name__ == '__main__':
    main()
