#!/usr/bin/env python3
"""Exercise checked json.stringify through the real linked encoder providers.

Usage: verify_stringify.py STAGE --previous OLD_BOOTSTRAP --ku KU --sanitize
Use --core-only with a stage directory or ku-bootstrap for plan and C checks.
"""
from argparse import ArgumentParser
import json
from pathlib import Path
from subprocess import DEVNULL, run
from tempfile import TemporaryDirectory

TEXT = 'fn Test(&text: str): str! { return json.stringify(text) }\n'
ARRAY = 'fn Test(&items: [str]): str! { return json.stringify(items) }\n'
MIX = '''fn Test(&text: str, &items: [str]): str! {
    first = json.encode(text)?
    println(first)
    line = json.stringify(items)?
    println(line)
    again = json.encode(items)?
    println(again)
    return json.stringify(text)
}
'''
APP = '''import "std.cli"
import { Test } from "./api.ku"
fn main(): null! {
    inputs = cli.args()?
    value = inputs[0].clone()
    result = Test(value, inputs)?
    println(result)
    println(value.len())
    println(inputs.len())
    return ok(null)
}
'''
PATH = 'std/json.ku'
ENCODERS = {
    18: ('ku_linked_dep_json_encode', 'KuBootstrapJsonEncode', 'BuiltinArray', 'const KuGuardStringArray*'),
    20: ('ku_linked_dep_json_encode_str', 'KuBootstrapJsonEncodeStr', 'Builtin', 'const KuProjectionString*'),
}


def require(ok, detail):
    if not ok:
        raise AssertionError(detail)


def invoke(root, *argv, reject=None, timeout=90):
    p = run(argv, cwd=root, stdin=DEVNULL, capture_output=True, timeout=timeout)
    if reject:
        good = p.returncode == 1 and not p.stdout and f'|{reject}|'.encode() in p.stderr
    else:
        good = p.returncode == 0 and not p.stderr
    require(good, (root.name, argv[:2], reject, p.returncode, p.stderr[:400], p.stdout[:150]))
    return p.stdout


def emit(root, tool, source, reject=None):
    (root / 'api.ku').write_text(source, encoding='utf-8')
    return tuple(invoke(root, tool, mode, 'modules.txt', 'Test', reject=reject)
                 for mode in ('emit-unit-plan', 'emit-unit'))


def verify_plan(unit, nodes):
    require(unit['mode'] == 'linked-null', unit['mode'])
    deps = sorted(unit['dependencies'], key=lambda d: d['node'])
    require([d['node'] for d in deps] == nodes, deps)
    for dep in deps:
        symbol, _, kind, ctype = ENCODERS[dep['node']]
        require((dep['source_path'], dep['source_name'], dep['symbol']) == (PATH, 'encode', symbol), dep)
        signature = dep['signature']
        param, = signature['parameters']
        require((param['kind'], param['source_name'], param['passing'], param['c_type'])
                == (kind, 'str', 'view', ctype), param)
        result = signature['result']
        require(signature['returns_result'] and result['source_name'] == 'str'
                and result['c_type'] == 'KuBootstrapResult_KuProjectionString', result)


def probes(root, core, previous):
    (root / 'modules.txt').write_bytes(b'api.ku\n')
    # Source spelling changes no node IDs. Old encode and both new spellings
    # must have the same provider list, ownership handoffs and generated C.
    for name, source, nodes in [
        ('borrow', TEXT, [20]),
        ('owner', TEXT.replace('&text', 'text'), [20]),
        ('array', 'import "std.json"\n' + ARRAY, [18]),
        ('group', 'import { json } from "std"\n' + MIX, [18, 20]),
    ]:
        canonical = source.replace('json.stringify(', 'json.encode(')
        old = emit(root, previous, canonical)
        require(emit(root, core, canonical) == old, (name, 'changed encode output'))
        if name in ('borrow', 'array'):
            emit(root, previous, source, 'undefined_linked_dependency')
        alias = emit(root, core, source)
        require(alias == old, (name, 'different stringify output'))
        plan, code = alias
        verify_plan(json.loads(plan), nodes)
        for node in nodes:
            require(('= ' + ENCODERS[node][0] + '(').encode() in code, (name, 'missing call', node))
        print('equivalent plan and C', name, flush=True)
    undefined = 'undefined_linked_dependency'
    for name, source, reason in [
        ('shadow', TEXT.replace('return', 'json = 1\nreturn'), 'shadowed_linked_dependency'),
        ('parameter', TEXT.replace('Test(', 'Test(json: int, '), 'shadowed_linked_dependency'),
        ('different module', 'import "std.fs"\n' + TEXT.replace('json.', 'fs.'), undefined),
        ('wrong type', ARRAY.replace('[str]', '[int]'), undefined),
        ('extra argument', TEXT.replace('(text)', '(text, text)'), undefined),
        ('missing argument', TEXT.replace('(text)', '()'), undefined),
        ('different name', TEXT.replace('stringify', 'stringifyx'), undefined),
        ('result', TEXT.replace(': str!', ': int!'), 'linked_tail_result'),
        ('moved', 'fn Test(text:str):str! { owner=text return json.stringify(text) }\n',
         'unavailable_linked_binding'),
        ('owned array', 'fn Test():str! { values:[str]=["a"] return json.stringify(values) }\n', undefined),
    ]:
        emit(root, core, source, reason)
        print('rejected', name, flush=True)
    (root / 'std').mkdir()
    (root / PATH).write_bytes(b'fn Other():int {return 1}\n')
    (root / 'modules.txt').write_bytes(b'api.ku\nstd/json.ku\n')
    emit(root, core, TEXT, 'linked_builtin_collision')
    print('rejected provider path collision', flush=True)


def integrate(root, args):
    project = root / 'project'
    project.mkdir()
    entry = project / 'main.ku'
    entry.write_bytes(APP.encode())
    (project / 'api.ku').write_bytes(MIX.encode())
    driver = args.stage / 'bin/ku-stage5'
    native, linked = root / 'native', root / 'linked'
    invoke(project, args.ku, 'build', '--offline', '--release', entry, '-o', native)
    invoke(project, driver, 'check', entry)
    invoke(project, driver, 'build', entry, '-o', linked, '--cc', args.cc)
    output = root / 'generated'
    invoke(project, driver, 'emit-c', entry, '-o', output)
    units = [p['unit'] for p in json.loads((output / 'link-plan.json').read_bytes())['providers']]
    helper, = [u for u in units if u.get('export', {}).get('source_name') == 'Test']
    verify_plan(helper, [18, 20])
    providers = sorted((u['builtin'][1], u['symbol']) for u in units if u.get('builtin', [''])[0] == PATH)
    require(providers == [(k, v[1]) for k, v in ENCODERS.items()], providers)
    programs = [linked]
    if args.sanitize:
        checked = root / 'checked'
        invoke(root, args.cc, '-std=c11', '-O1', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
               '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', output / 'include',
               *sorted(output.glob('provider-*/unit.c')), '-o', checked)
        programs.append(checked)
    for vector in [[''], ['one', '', 'a b', '--'], ['汉字😀"\t\n\\\r', '\b\f\x1f'], ['x' * 8192]]:
        reference = invoke(root, native, *vector, timeout=10)
        first, many, again, last, length, count = reference.splitlines()
        require(first == last and many == again and json.loads(first) == vector[0]
                and json.loads(many) == vector and int(length) == len(vector[0])
                and int(count) == len(vector), ('invalid native oracle', reference[:200]))
        for program in programs:
            actual = invoke(root, program, *vector, timeout=10)
            require(actual == reference, (program, actual[:200], reference[:200]))
    print('native output, both providers and post-call string and array reads matched', flush=True)


def computed(root, args, core):
    from verify_finally_call import binaries
    from verify_int_iteration import emit
    source = '''struct Item { path: str }
fn Label(&item: Item): str! {
    return ok("[" + json.encode(item.path.clone())? + "]")
}
fn main(): null! {
    x = Item { path: "一" }
    println(Label(x)?)
    println(json.stringify(x.path.clone())?)
    println(x.path)
    return ok(null)
}
'''
    work = root / 'computed'
    work.mkdir()
    (work/'modules.txt').write_text('main.ku\n')
    (work/'main.ku').write_text(source)
    emit(work, args.previous, 'Label', 'undefined_linked_dependency')
    plan, code = emit(work, core, 'Label')
    require(plan and b'ku_linked_dep_json_encode' in code, 'missing projection encoder')
    binaries(work, args, source, '["一"]\n"一"\n一\n'.encode())


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--ku', type=Path)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    parser.add_argument('--core-only', action='store_true')
    parser.add_argument('--scratch', type=Path)
    args = parser.parse_args()
    if not args.core_only and (not args.ku or not args.stage.is_dir()):
        parser.error('binary checks require the stage directory and --ku')
    if args.core_only and args.sanitize:
        parser.error('--sanitize needs binary checks')
    for field in ('stage', 'previous', 'ku', 'scratch'):
        path = getattr(args, field)
        if path:
            setattr(args, field, path.resolve(strict=True))
    core = args.stage / 'bin/ku-bootstrap' if args.stage.is_dir() else args.stage
    with TemporaryDirectory(prefix='ku-stringify-', dir=args.scratch) as temp:
        root = Path(temp).resolve()
        cases = root / 'cases'
        cases.mkdir()
        probes(cases, core, args.previous)
        if not args.core_only:
            computed(root, args, core)
            integrate(root, args)


if __name__ == '__main__':
    main()
