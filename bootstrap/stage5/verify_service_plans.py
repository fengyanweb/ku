#!/usr/bin/env python3
"""Compare two Stage5 installations on the four network projects, link only.

Run beside verify_compat.py with FIRST/stage5 SECOND/stage5 --fixtures CHECKOUT.
The original generic-layout matrix and all live-service oracles remain separate.
"""
import argparse
from hashlib import sha256
from itertools import islice
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import verify_compat as compat


# Original row -> expected lowering, checked one-based IR sites, SHA of
# [relative source name, all input SHA including locks, staged module SHA].
CASES = {
    162: ('http-service', [67, 73, 100, 106, 142, 157, 163, 169],
          '1aa8459d44c91c9da6c25d99d7cec7e62188a14d79e29cd8f5088acdb442661c'),
    163: ('http-task-client', [90],
          '7bc6fb5082582bf29de59eb04624a627761a6aa5991a3d79ea156449371ad6c4'),
    164: ('http-task-pg', [224, 399, 414, 536, 611],
          '50ecbde3ad423161af19d50c89fa269904c77c2f3a27d13a847bf727401e5ccb'),
    179: ('http-service', [166, 172, 178],
          '523abb18eeb20db940912640183d824a1315954266e60b4b82fd05c29848f44b'),
}


def require(value, why):
    if not value:
        raise ValueError(why)


def digest(value):
    return sha256(json.dumps(value, sort_keys=True, separators=(',', ':')).encode()).hexdigest()


def tree(root):
    files = {}
    for path in root.rglob('*'):
        require(not path.is_symlink(), ('unexpected symlink', path))
        if not path.is_dir():
            require(path.is_file(), ('non-file', path))
            files[path.relative_to(root).as_posix()] = sha256(path.read_bytes()).hexdigest()
    return files


def image(stage):
    files = tree(stage)
    pin = files.pop('sha256.json')
    require(files == json.loads((stage / 'sha256.json').read_bytes()), ('installation drift', stage))
    return pin


def call(cwd, *args):
    rc, output, err = compat.invoke(list(args), cwd)
    require(rc == 0 and not err, (args[:2], rc, err[:750]))
    return output


def sites(ops, client):
    result = []
    for stmt in ops:
        if stmt['kind'] != ('TryUnwrap' if client else 'ExprStmt') or len(stmt['args']) != 1:
            continue
        node = ops[stmt['args'][0] - 1]
        if node['kind'] != 'Call' or len(node['args']) != (2 if client else 3):
            continue
        field = ops[node['args'][0] - 1]
        if field['kind'] != 'Field' or len(field['args']) != 1:
            continue
        receiver = ops[field['args'][0] - 1]
        if receiver['kind'] != 'Variable' or receiver['text'] != ('http' if client else 'app'):
            continue
        if client and field['text'] == 'request':
            result.append(node['id'])
        if not client and field['text'] in ('get', 'post'):
            require(ops[node['args'][1] - 1]['kind'] == 'String', 'missing route path')
            result.append(stmt['id'])
    return result


def typed_entry(plan, src, mode, expected):
    unit, = [item['unit'] for item in plan['providers'] if item['unit'].get('mode') == mode]
    export = unit['export']
    ops = plan['operations'][src]
    node = export['node']
    client = mode == 'http-task-client'
    symbol = 'ku_stage_service_entry' if mode == 'http-service' else 'ku_stage_task_entry'
    result = dict(kind='Builtin', source_name='null', source_path=None, node=0, c_type='uint8_t', passing='value')
    require(unit['schema'] == 'ku-bootstrap-link-plan-v1' and
            export['source_path'] == src and plan['entry'] == [src, node] and
            export['symbol'] == symbol and export['signature'] ==
            dict(parameters=[], result=result, returns_result=False), 'entry ABI')
    require(ops[-1]['kind'] == 'Program' and node in ops[-1]['args'] and
            ops[node - 1]['kind'] == ('AsyncFunction' if client else 'Function') and
            ops[node - 1]['text'] == export['source_name'] == 'main', 'entry declaration')
    key = 'http_client_calls' if client else 'http_route_statements'
    require(sites(ops, client) == plan[key] == expected, ('unexpected request/route sites', key))
    if mode == 'http-service':
        require(all(i in ops[node - 1]['regions'][0] for i in expected), 'wrong handler owner')
    return export


def exercise(stage, work, case, contract, cc):
    label, original, src, expected, argv, stdin = case
    mode, ids, source_pin = contract
    require(expected is None and not argv and not stdin, 'unexpected process oracle')
    tools, runtime = stage / 'bin', stage / 'bootstrap/stage5/runtime'
    staging, project, inspection = work / 'sources', work / 'project', work / 'inspect'
    staging.mkdir()
    inspection.mkdir()
    files = call(original, tools / 'ku-graph', src, '--stage-interop', staging).decode().splitlines()
    require(files and files[0] == src and sorted(files) == sorted(tree(staging)), 'graph mismatch')
    sources = compat.inputs_for(original, files, label)
    require(digest([label, compat.hashes(sources), tree(staging)]) == source_pin, ('fixture drift', label))
    compat.materialize(project, sources)
    operations = {}
    for name in files:
        (inspection / 'module.ku').write_bytes(compat.local(staging, name).read_bytes())
        (inspection / 'mode').write_bytes(b'declared' if name == src else b'linked')
        data = call(inspection, tools / 'ku-flow')
        operations[name] = [json.loads(line) for line in data.splitlines()]
        if name == src:
            declared = data
    compiler, out, exe = tools / 'ku-stage5', work / 'generated', work / 'app'
    opts = [src, '--root', project]
    call(project, compiler, 'check', *opts)
    plan = json.loads(call(project, compiler, 'ir', *opts))
    call(project, compiler, 'emit-c', *opts, '-o', out)
    require(plan['schema'] == 'ku.stage5.project-ir.v1' and plan['operations'] == operations and
            plan == json.loads((out / 'link-plan.json').read_bytes()), 'IR mismatch')
    export = typed_entry(plan, src, mode, ids)
    generated = tree(out)
    units = [entry['c_sha256'] for entry in plan['providers']]
    require(sum(k.endswith('/emitted.c') for k in generated) == len(units), 'extra provider')
    for i, pin in enumerate(units):
        folder = f'provider-{i:04d}/'
        require(generated.get(folder + 'emitted.c') == pin and folder + 'unit.c' in generated,
                ('unverified provider', label, i))
        if plan['providers'][i]['unit'].get('mode') != mode:
            continue
        code = (out / folder / 'emitted.c').read_bytes()
        if mode == 'http-service':
            require((out / 'include/ku_stage_http.h').read_bytes() == (runtime / 'ku_stage_http.h').read_bytes()
                    and [int(k) + 1 for k in re.findall(rb'    ku_register_leaf_(\d+)\(app\);', code)] == ids,
                    'HTTP runtime or registration mismatch')
        else:
            image_dir = runtime / ('task-pg' if mode == 'http-task-pg' else 'task-http')
            (inspection / 'declared.ir').write_bytes(declared)
            shutil.copytree(image_dir / 'runtime', inspection / 'runtime')
            require(len(units) == 1 and code == call(inspection, image_dir / 'generator'),
                    'task generator mismatch')
            if mode == 'http-task-pg':
                require(export['node'] == 654 and b'X(392,32) X(529,2)' in code, 'PG task mapping')
    call(project, compiler, 'build', *opts, '--cc', cc, '-o', exe)
    require(exe.is_file() and not exe.is_symlink() and os.access(exe, os.X_OK) and
            tree(project) == compat.hashes(sources), 'link failed or sources changed')
    return dict(case=label, inputs=source_pin, mode=mode, sites=ids, export=export,
                plan=digest(plan), units=units, generated=digest(generated),
                binary=sha256(exe.read_bytes()).hexdigest())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('first', type=Path)
    parser.add_argument('second', type=Path)
    parser.add_argument('--fixtures', type=Path, default=compat.ROOT)
    parser.add_argument('--cc', type=Path, default=Path('/usr/bin/clang'))
    args = parser.parse_args()
    cc = args.cc.absolute()
    compat.ROOT = args.fixtures.resolve(strict=True)
    stages = [p.resolve(strict=True) for p in (args.first, args.second)]
    require(not (stages[0] / 'bin/ku-stage5').samefile(stages[1] / 'bin/ku-stage5'), 'same installation')
    pins = list(map(image, stages))
    rows, differences = {}, {}
    with tempfile.TemporaryDirectory(prefix='ku-service-plans-') as scratch:
        root = Path(scratch).resolve()
        for d in ('bin', 'home', 'tmp'):
            (root / d).mkdir()
        for name in ('clang', 'as', 'ld', 'xcrun'):
            (root / 'bin' / name).symlink_to(Path('/usr/bin') / name)
        os.environ.clear()
        os.environ.update(PATH=str(root / 'bin'), HOME=str(root / 'home'), TMPDIR=str(root / 'tmp'),
                          CC=str(cc), KU_CC=str(cc), LC_ALL='C')
        jobs = dict(enumerate(islice(compat.examples(), max(CASES) - 155), 156))
        for i, contract in CASES.items():
            rows[i] = []
            for stage in stages:
                with tempfile.TemporaryDirectory(dir=root) as work:
                    rows[i].append(exercise(stage, Path(work), jobs[i], contract, cc))
            before, after = rows[i]
            if before != after:
                differences[i] = [key for key in before if before[key] != after[key]]
    require(list(map(image, stages)) == pins, 'installation changed')
    print(json.dumps(dict(installations=pins, linked_only=True, executed=False, matrix_credit=False,
                          paired=rows, differences=differences), sort_keys=True, indent=2))
    require(not differences, ('generation mismatch', differences))


if __name__ == '__main__':
    main()
