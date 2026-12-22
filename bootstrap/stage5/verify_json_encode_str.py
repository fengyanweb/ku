"""Check coexisting Stage5 JSON providers 18 and 20; no new link for an unused encoder."""
from argparse import ArgumentParser
from copy import deepcopy
import json
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory

TAIL = 'fn Test(&text: str): str! { return json.encode(text) }\n'
MIX = '''fn Test(&text: str, &items: [str]): str! {
    first = json.encode(text)?
    println(first)
    line = json.encode(items)?
    println(line)
    return json.encode(text)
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
FAULT = r'''
static void rejected(const KuProjectionString *a, const char *code) {
    KuBootstrapResult_KuProjectionString r = KuBootstrapJsonEncodeStr(a);
    assert(!r.ok && !r.value.ptr && !live);
    equal(r.error.domain, "json");
    equal(r.error.code, code);
}
int main(void) {
    uint8_t raw[] = {0, '\t', 8, 12, 31, '"', '\\'};
    KuProjectionString s = {raw, sizeof raw, sizeof raw, 0};
    KuBootstrapResult_KuProjectionString r = KuBootstrapJsonEncodeStr(&s);
    assert(r.ok && live == 1 && r.value.ptr != s.ptr);
    equal(r.value, "\"\\u0000\\t\\u0008\\u000c\\u001f\\\"\\\\\"");
    ku_sj_drop_str(&r.value);
    assert(!live && raw[5] == '"' && raw[6] == '\\');
    fail = 1;
    rejected(&s, "out_of_memory");
    fail = 0;
    rejected(NULL, "stringify_error");
    s.capacity -= 1;
    rejected(&s, "stringify_error");
    s = (KuProjectionString){NULL, 1, 0, 0};
    rejected(&s, "stringify_error");
    raw[0] = 0xff;
    s = (KuProjectionString){raw, 1, 0, 0};
    rejected(&s, "stringify_error");
    static uint8_t large[1000000];
    memset(large, 'a', sizeof large);
    s = (KuProjectionString){large, 999998, sizeof large, 0};
    r = KuBootstrapJsonEncodeStr(&s);
    assert(r.ok && r.value.len == sizeof large && live == 1);
    ku_sj_drop_str(&r.value);
    s.len++;
    rejected(&s, "stringify_error");
    assert(!live);
    return 0;
}
'''

def plans(root, core, lib):
    reference = deepcopy(lib['REF'])
    reference.update(node=20, symbol='ku_linked_dep_json_encode_str')
    reference['signature']['parameters'][0].update(kind='Builtin', c_type='const KuProjectionString*')
    run = lib['run']
    cases = {
        'borrow': (TAIL, [reference]),
        'owner': (TAIL.replace('&text', 'text'), [reference]),
        'named': ('import { json } from "std"\n' + TAIL, [reference]),
        'both': (MIX, [reference, lib['REF']]),
        'bad-type': (TAIL.replace('&text: str', 'text: int'), 'undefined_linked_dependency'),
        'wrong-result': (TAIL.replace(': str!', ': int!'), 'linked_tail_result'),
        'shadowed': (TAIL.replace('return', 'json = 1\nreturn'), 'shadowed_linked_dependency'),
        'collision': (TAIL, 'linked_builtin_collision'),
        'moved': ('fn Test(text: str): str! { owner = text return json.encode(text) }\n', 'unavailable_linked_binding'),
        'owned-array': ('fn Test():str! { values:[str] = ["test"] return json.encode(values) }\n', 'undefined_linked_dependency'),
    }
    for case, (source, checks) in cases.items():
        here = root / case
        here.mkdir()
        (here / 'api.ku').write_bytes(source.encode())
        paths = 'api.ku\n'
        if case == 'collision':
            (here / 'std').mkdir()
            (here / lib['PATH']).write_bytes(b'fn Other():int {return 1}\n')
            paths += lib['PATH'] + '\n'
        (here / 'modules.txt').write_bytes(paths.encode())
        if isinstance(checks, str):
            for mode in ('emit-unit-plan', 'emit-unit'):
                run(here, core, mode, 'modules.txt', 'Test', rc=1, diagnostic=('|' + checks + '|').encode())
        else:
            unit = json.loads(run(here, core, 'emit-unit-plan', 'modules.txt', 'Test'))
            deps = [d for d in unit['dependencies'] if d['source_path'] == lib['PATH']]
            order = lambda dep: dep['node']
            if unit['mode'] != 'linked-null' or sorted(deps, key=order) != sorted(checks, key=order):
                raise AssertionError((case, deps))
            c = run(here, core, 'emit-unit', 'modules.txt', 'Test')
            if any((d['symbol'] + '(').encode() not in c for d in checks):
                raise AssertionError(case)
        print(case, 'ok', flush=True)


def compare(root, args, lib):
    run = lib['run']
    app = root / 'app'
    app.mkdir()
    src = app / 'main.ku'
    src.write_bytes(APP.encode())
    (app / 'api.ku').write_bytes(MIX.encode())
    stage = args.stage.resolve(strict=True)
    driver = stage / 'bin/ku-stage5'
    native = root / 'native'
    linked = root / 'linked'
    out = root / 'c'
    run(app, args.ku.resolve(strict=True), 'build', '--offline', '--release', src, '-o', native)
    run(app, driver, 'build', src, '-o', linked, '--cc', args.cc)
    run(app, driver, 'emit-c', src, '-o', out)
    units = [provider['unit'] for provider in json.loads((out / 'link-plan.json').read_bytes())['providers']]
    deps = [u for u in units if u.get('builtin', [''])[0] == lib['PATH']]
    if deps != [lib['PROVIDER'], {'builtin': [lib['PATH'], 20], 'symbol': 'KuBootstrapJsonEncodeStr'}]:
        raise ValueError(('unexpected JSON ABI', deps))
    runtime = stage / 'bootstrap/stage5/runtime'
    provider, = [p for p in out.glob('provider-*/emitted.c') if p.read_bytes() == (runtime / 'json_encode_str.c').read_bytes()]
    if args.sanitize:
        flags = [args.cc, '-std=c11', '-O1', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
                 '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include']
        prefix = lib['FAULT'].split('static void rejected(', 1)[0]
        (root / 'fault.c').write_bytes((prefix + FAULT).encode())
        run(root, *flags, '-I', provider.parent, 'fault.c', '-o', root / 'fault')
        run(root, root / 'fault')
    for vector in [[''], ['x', 'y'], ['汉字🔧"\t\n\\\r', 'z'], ['\b\f\x1f'], ['x' * 8192]]:
        wanted = run(root, native, *vector)
        got = run(root, linked, *vector)
        if wanted != got or len(got.splitlines()) != 5:
            raise AssertionError((vector[0][:32], wanted[:200], got[:200]))
        first, many, last, size, count = got.splitlines()
        if first != last or json.loads(first) != vector[0] or json.loads(many) != vector or int(size) != len(vector[0]) or int(count) != len(vector):
            raise AssertionError(('post-encode ownership or data mismatch', first[:200]))
    src.write_bytes(('fn main() { println(0) }\n' + TAIL).encode())
    spare = root / 'unused'
    run(app, driver, 'emit-c', src, '-o', spare)
    if b'KuBootstrapJsonEncode' in (spare / 'link-plan.json').read_bytes() or (spare / 'include/strings_json.h').exists():
        raise AssertionError('unused provider retained')
    print('borrowed source, mixed provider closure, bytes and unused dependencies verified')


if __name__ == '__main__':
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('core', type=Path)
    parser.add_argument('--helper', type=Path, default=Path(__file__).with_name('verify_json_encode_view.py'))
    parser.add_argument('--stage', type=Path)
    parser.add_argument('--ku', type=Path)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    opts = parser.parse_args()
    if bool(opts.stage) != bool(opts.ku) or (opts.sanitize and not opts.stage):
        parser.error('use --stage and --ku together, optionally with --sanitize')
    helpers = runpy.run_path(str(opts.helper))
    with TemporaryDirectory() as d:
        work = Path(d).resolve()
        plans(work, opts.core.resolve(strict=True), helpers)
        if opts.stage:
            compare(work, opts, helpers)
