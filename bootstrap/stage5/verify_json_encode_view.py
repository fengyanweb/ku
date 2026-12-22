"""Verify checked json.encode([str] View) on the linked path.

Pass ku-bootstrap alone to check emit-unit-plan / emit-unit. With --stage and
--ku, also link an application, compare it with the offline native reference,
and compile the emitted C and the provider fault tests under ASan/UBSan.
"""
from argparse import ArgumentParser
from filecmp import cmp
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


# Keep this helper identical to apps/devtools/process/src/api.ku. No process
# provider, environment reader or foreign call is needed to execute it.
LIMITED = '''fn encodeArgs(&arguments: [str]): str! {
    if (arguments.len() > 128) fail "at most 128 arguments"
    bytes = 0
    for i in arguments.len() {
        bytes += arguments[i].byte_len()
        if (bytes > 65536) fail "arguments exceed 65536 UTF-8 bytes"
    }
    return json.encode(arguments)
}
'''
REPEAT = '''fn Encode(&items: [str]): str! {
    checked = encodeArgs(items)?
    println(checked)
    twice = json.encode(items)?
    println(twice)
    return json.encode(items)
}
'''
APP = '''import "std.cli"
import { Encode } from "./api.ku"
fn main(): null! {
    values = cli.args()?
    text = Encode(values)?
    println(text)
    println(values.len())
    return ok(null)
}
'''
TAIL = 'fn Test(&items: [str]): str! { return json.encode(items) }\n'
PATH = 'std/json.ku'
SYMBOL = 'ku_linked_dep_json_encode'
REF = {'source_path': PATH, 'node': 18, 'source_name': 'encode', 'symbol': SYMBOL,
       'signature': {'parameters': [{'kind': 'BuiltinArray', 'source_name': 'str',
                                     'source_path': None, 'node': 0, 'passing': 'view',
                                     'c_type': 'const KuGuardStringArray*'}],
                     'result': {'kind': 'Builtin', 'source_name': 'str', 'source_path': None,
                                'node': 0, 'passing': 'value', 'c_type': 'KuBootstrapResult_KuProjectionString'},
                     'returns_result': True}}
PROVIDER = {'builtin': [PATH, 18], 'symbol': 'KuBootstrapJsonEncode'}
REJECT = {
    'shadow-local': (TAIL.replace('return', 'json = 1\nreturn'), 'shadowed_linked_dependency'),
    'shadow-parameter': (TAIL.replace('Test(', 'Test(json: int, '), 'shadowed_linked_dependency'),
    'shadow-declaration': ('fn json(): int { return 0 }\n' + TAIL, 'undefined_linked_dependency'),
    'wrong-module': ('import "std.fs"\n' + TAIL.replace('json.', 'fs.'), 'undefined_linked_dependency'),
    'missing-arg': (TAIL.replace('encode(items)', 'encode()'), 'undefined_linked_dependency'),
    'extra-arg': (TAIL.replace('encode(items)', 'encode(items,items)'), 'undefined_linked_dependency'),
    'wrong-view': (TAIL.replace('[str]', '[int]'), 'undefined_linked_dependency'),
    'wrong-result': (TAIL.replace(': str!', ': int!'), 'linked_tail_result'),
    'unchecked': (TAIL.replace(': str!', ': str'), None),
    'collision': (TAIL, 'linked_builtin_collision'),
    'moved-owner': ('''import "std.cli"
fn Borrow(&items:[str]):str! { return json.encode(items) }
fn Test():str! { values=cli.args()? saved=values return Borrow(values) }
''', 'unavailable_linked_binding'),
}


def run(root, *argv, rc=0, diagnostic=None):
    proc = subprocess.run(argv, cwd=root, stdin=subprocess.DEVNULL, capture_output=True, timeout=120)
    if (proc.returncode != rc or (rc == 0 and proc.stderr) or
            (rc and (not proc.stderr or proc.stdout or (diagnostic and diagnostic not in proc.stderr)))):
        raise ValueError((argv[:3], proc.returncode, proc.stderr[:350], proc.stdout[:150]))
    return proc.stdout if not rc else proc.stderr


def dependency(unit):
    found = [d for d in unit['dependencies'] if d['source_path'] == PATH]
    if unit['mode'] != 'linked-null' or found != [REF]:
        raise ValueError(('wrong linked encoder', unit))


def probe(root, core, previous):
    valid = {'api': (LIMITED, 'encodeArgs'), 'repeat': (LIMITED + REPEAT, 'Encode'),
             'std': ('import "std.json"\n' + TAIL, 'Test'),
             'group': ('import { json } from "std"\n' + TAIL, 'Test')}
    for name in [*valid, *REJECT]:
        cwd = root / name
        cwd.mkdir()
        source, symbol = valid[name] if name in valid else (REJECT[name][0], 'Test')
        (cwd / 'api.ku').write_bytes(source.encode())
        paths = 'api.ku\n'
        if name == 'collision':
            (cwd / 'std').mkdir()
            (cwd / PATH).write_bytes(b'fn Other():int {return 1}\n')
            paths += PATH + '\n'
        (cwd / 'modules.txt').write_bytes(paths.encode())
        if name == 'api' and previous:
            run(cwd, previous, 'emit-unit-plan', 'modules.txt', symbol, rc=1,
                diagnostic=b'|undefined_linked_dependency|')
        if name in REJECT:
            reason = REJECT[name][1]
            for mode in ('emit-unit-plan', 'emit-unit'):
                run(cwd, core, mode, 'modules.txt', symbol, rc=1,
                    diagnostic=f'|{reason}|'.encode() if reason else b'error|bootstrap.')
        else:
            dependency(json.loads(run(cwd, core, 'emit-unit-plan', 'modules.txt', symbol)))
            c = run(cwd, core, 'emit-unit', 'modules.txt', symbol)
            if ('result = ' + SYMBOL + '(').encode() not in c or b'ku_sj_encode(' in c:
                raise ValueError(('missing external encoder', name))
        print('core', name, 'rejected' if name in REJECT else 'linked plan and C', flush=True)


# This TU includes the actual emitted builtin. Only its allocation is faulted.
FAULT = r'''
#include <assert.h>
#include <stdlib.h>
#include <string.h>
static int fail, live;
static void *take(size_t n) {
    if (fail) return NULL;
    void *p = malloc(n);
    assert(p);
    ++live;
    return p;
}
static void release(void *p) {
    if (p) { assert(live > 0); --live; }
    free(p);
}
#define malloc(n) take(n)
#define free(p) release(p)
#include "emitted.c"
#undef malloc
#undef free
static void equal(KuProjectionString text, const char *s) {
    assert(text.len == strlen(s) && !memcmp(text.ptr, s, text.len));
}
static void rejected(const KuGuardStringArray *a, const char *code) {
    KuBootstrapResult_KuProjectionString r = KuBootstrapJsonEncode(a);
    assert(!r.ok && !r.value.ptr && !live);
    equal(r.error.domain, "json");
    equal(r.error.code, code);
    assert(r.error.message.len);
}
int main(void) {
    static uint8_t bytes[KU_SJ_MAX_OUTPUT];
    KuProjectionString text = {bytes, sizeof(bytes)-4, 0, 0};
    KuGuardStringArray a = {1, &text, 1};
    memset(bytes, 'a', sizeof(bytes));
    KuBootstrapResult_KuProjectionString r = KuBootstrapJsonEncode(&a);
    assert(r.ok && live == 1 && r.value.len == sizeof(bytes) && r.value.storage == KU_PROJECTION_STRING_OWNED);
    assert(r.value.ptr != bytes && text.ptr == bytes && a.data == &text);
    ku_sj_drop_str(&r.value);
    ++text.len;
    rejected(&a, "stringify_error");
    text.len=1;
    bytes[0]=0xff;
    rejected(&a, "stringify_error");
    bytes[0]='x';
    fail=1;
    rejected(&a, "out_of_memory");
    fail=0;
    r=KuBootstrapJsonEncode(&a);
    assert(r.ok);
    equal(r.value, "[\"x\"]");
    ku_sj_drop_str(&r.value);
    rejected(NULL, "stringify_error");
    a.len=2;
    rejected(&a, "stringify_error");
    a.len=1;
    a.data=NULL;
    rejected(&a, "stringify_error");
    assert(!live);
    return 0;
}
'''


def integrate(root, stage, ku, cc):
    cwd = root / 'app'
    cwd.mkdir()
    source = cwd / 'main.ku'
    helper = cwd / 'api.ku'
    source.write_bytes(APP.encode())
    helper.write_bytes((LIMITED + REPEAT).encode())
    driver = stage / 'bin/ku-stage5'
    run(cwd, ku, 'build', '--offline', '--release', source, '-o', root / 'native')
    run(cwd, driver, 'build', source, '-o', root / 'linked', '--cc', cc)
    out = root / 'c'
    run(cwd, driver, 'emit-c', source, '-o', out)
    units = [p['unit'] for p in json.loads((out / 'link-plan.json').read_bytes())['providers']]
    found = [u for u in units if u.get('builtin', [''])[0] == PATH]
    if found != [PROVIDER]:
        raise ValueError(('wrong provider closure', found))
    encoders = [u for u in units if u.get('export', {}).get('source_name') in ('Encode', 'encodeArgs')]
    if len(encoders) != 2:
        raise ValueError('missing linked helper')
    for unit in encoders:
        dependency(unit)
    bridge, = (p for p in out.glob('provider-*/emitted.c') if p.read_bytes() == (stage / 'bootstrap/stage5/runtime/json_encode.c').read_bytes())
    for header in ('cli_utf8.h', 'strings_json.h'):
        if (out / 'include' / header).read_bytes() != (stage / 'bootstrap/stage5/runtime' / header).read_bytes():
            raise ValueError('incorrect provider header ' + header)
    flags = [cc, '-std=c11', '-O1', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
             '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include']
    run(root, *flags, *sorted(out.glob('provider-*/unit.c')), '-o', root / 'checked')
    (root / 'fault.c').write_bytes(FAULT.encode())
    run(root, *flags, '-I', bridge.parent, 'fault.c', '-o', root / 'fault')
    run(root, root / 'fault')
    # An unused definition may be inspected but cannot pull the encoder into main.
    source.write_bytes(('fn main(){ println(0) }\n' + TAIL).encode())
    spare = root / 'unused'
    run(cwd, driver, 'emit-c', source, '-o', spare)
    if ((spare / 'include/strings_json.h').exists() or
            b'KuBootstrapJsonEncode' in (spare / 'link-plan.json').read_bytes()):
        raise ValueError('unused encoder provider retained')
    source.unlink()
    helper.unlink()
    vectors = [[], ['', '汉字😀', '"', '\\', '\n', '\t', '--'], [''] * 128]
    # Windows has a shorter process command-line ceiling.
    if os.name != 'nt':
        vectors.append(['汉' * 8192, 'y' * 24576, 'z' * 16384])
    for vector in vectors:
        line = json.dumps(vector, ensure_ascii=False, separators=(',', ':')).encode() + b'\n'
        expected = line * 3 + f'{len(vector)}\n'.encode()
        for name in ('native', 'linked', 'checked'):
            if run(root, root / name, *vector) != expected:
                raise ValueError(('argument JSON or post-call ownership', name))
    for name in ('linked', 'checked'):
        err = run(root, root / name, *(['x'] * 129), rc=1)
        if err != b'at most 128 arguments\n':
            raise ValueError(('argument guard', name, err))
        if os.name != 'nt':
            err = run(root, root / name, *vectors[-1], '!', rc=1)
            if err != b'arguments exceed 65536 UTF-8 bytes\n':
                raise ValueError(('byte guard', name, err))
    print('verified linked provider, reference, sanitizer, faults and unused closure')


if __name__ == '__main__':
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('core', type=Path, help='ku-bootstrap executable')
    parser.add_argument('--previous', type=Path, help='previous ku-bootstrap executable')
    parser.add_argument('--api', type=Path, help='compare unchanged helper with process/src/api.ku')
    parser.add_argument('--stage', type=Path, help='installed stage5 root')
    parser.add_argument('--ku', type=Path, help='native reference executable')
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    core = args.core.resolve(strict=True)
    if args.api and args.api.read_bytes().count(LIMITED.encode()) != 1:
        parser.error('devtools/process encodeArgs differs from the regression fixture')
    if bool(args.stage) != bool(args.ku):
        parser.error('use --stage and --ku together')
    if args.stage and not cmp(args.stage / 'bin/ku-bootstrap', core, shallow=False):
        parser.error('staged core differs from the compiler being probed')
    with TemporaryDirectory(prefix='ku-encode-view-') as directory:
        work = Path(directory).resolve()
        probe(work, core, args.previous and args.previous.resolve(strict=True))
        if args.stage:
            integrate(work, args.stage.resolve(strict=True), args.ku.resolve(strict=True), args.cc)
