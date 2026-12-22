#!/usr/bin/env python3
"""Check string-array JSON lowering against the Rust native compiler.

verify_strings_json.py STAGE5_ROOT --ku KU [--sanitizers]
The actual child program is read from the original source tree. All build
products, fuzz arguments and allocation hooks are local to a temporary dir.
"""
import argparse
import hashlib
import json
from pathlib import Path
import random
import subprocess
import tempfile


def entry(body, imported=True):
    prefix = 'import {cli} from "std"\n' if imported else ''
    return prefix + 'fn main():null!{ ' + body + ' return ok(null)}\n'


def cases():
    return {
        'again': entry('a=cli.args()? println(json.encode(a)?) println(json.encode(a)?) println(a.len())'),
        'owned': entry('a=cli.args()? b=a println(json.encode(b.clone())?) println(json.encode(b)?)'),
        'nested': entry('println(json.encode(json.encode(cli.args()?)?)?)'),
        'typed': entry('a:[str]=cli.args()? text:str=json.encode(a)? print(text)'),
        'replace': entry('a=cli.args()? z=json.encode(a)? println(z) z=json.encode(a)? println(z)'),
        'array': entry('a=cli.args()? x=a[0].clone() println(json.encode([x,"汉字"])?)'),
        'scalar': entry('a=cli.args()? println(json.encode(a[0])?)'),
        'literal': entry('v=["one","two"] println(json.encode(v)?)', imported=False),
        'empty': entry('x:[str]=[] println(json.encode(x)?)', imported=False),
    }


BAD = {
    'moved': entry('a=cli.args()? b=a println(json.encode(a)?)'),
    'consumed': entry('a=cli.args()? x=a[0].clone() println(json.encode([x])?) println(x)'),
    'borrow': entry('a=cli.args()? println(json.encode([a[0]])?)'),
    'json_shadow': entry('a=cli.args()? json="x" println(json.encode(a)?)'),
    'cli_shadow': entry('cli="x" a=cli.args()? println(json.encode(a)?)'),
    'call_shadow': entry('a=cli.args()? println=2 println(json.encode(a)?)'),
    'ok_shadow': entry('a=cli.args()? z=json.encode(a)? ok=0'),
    'missing_import': entry('a=cli.args()? println(json.encode(a)?)', imported=False),
    'unbound': entry('a=cli.args()? println(json.encode(alias)?)'),
    'wrong_annotation': entry('a=cli.args()? x:int=json.encode(a)? println(x)'),
    'duplicate': entry('a=cli.args()? x:str=json.encode(a)? x:str=json.encode(a)?'),
    'constant': entry('V=cli.args()? V=cli.args()? println(json.encode(V)?)'),
}

FAULT = r'''
#include <assert.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>
#include <stdint.h>
static size_t live, attempts, fail_at;
static void *alloc(size_t n, size_t size) {
    if (++attempts == fail_at) return NULL;
    void *p = calloc(n,size);
    assert(p);
    ++live;
    return p;
}
static void release(void *p) {
    if (p) { assert(live); --live; }
    free(p);
}
#define malloc(n) alloc(1,n)
#define calloc(n,s) alloc(n,s)
#define free(p) release(p)
#include "strings_json.h"
#undef malloc
#undef calloc
#undef free
int main(void) {
    uint8_t bytes[]={0,'\b','\f','\r','\t','\n','"','\\',0xf0,0x9f,0x98,0x80};
    KuProjectionString in={bytes,sizeof(bytes),0,0}, out={0};
    KuBootstrapResultNull rc=ku_sj_encode(&in,1,true,&out);
    static const char expected[]="[\"\\u0000\\u0008\\u000c\\r\\t\\n\\\"\\\\\xf0\x9f\x98\x80\"]";
    assert(rc.ok && out.len==sizeof(expected)-1 && !memcmp(out.ptr,expected,out.len));
    KuGuardStringArray src={0}, dest={0};
    assert(ku_sj_new_array(2,&src));
    assert(ku_sj_clone_str(out,&src.data[0]));
    ku_sj_take_str(&src.data[1],&out);
    assert(!out.ptr && live==3);
    for (size_t site=1;site<=3;++site) {
        attempts=0; fail_at=site;
        assert(!ku_sj_clone_array(src,&dest));
        assert(!dest.data && !dest.len && live==3);
    }
    attempts=0; fail_at=1;
    rc=ku_sj_encode(src.data,src.len,true,&out);
    assert(!rc.ok && !out.ptr && live==3);
    attempts=0; fail_at=0;
    assert(ku_sj_clone_array(src,&dest));
    assert(live==6);
    ku_sj_take_array(&src,&dest);
    assert(live==3 && !dest.data);
    ku_sj_drop_array(&src);
    ku_sj_drop_array(&dest);
    assert(!live);
    bytes[0]=0xff;
    assert(!ku_sj_encode(&in,1,true,&out).ok && !out.ptr && !live);
    uint8_t *data=malloc(KU_SJ_MAX_OUTPUT);
    assert(data);
    memset(data,'x',KU_SJ_MAX_OUTPUT);
    KuProjectionString edge={data,KU_SJ_MAX_OUTPUT-4,0,0};
    assert(ku_sj_encode(&edge,1,true,&out).ok && out.len==KU_SJ_MAX_OUTPUT);
    ku_sj_drop_str(&out);
    edge.len++;
    assert(!ku_sj_encode(&edge,1,true,&out).ok && !out.ptr && !live);
    free(data);
    return 0;
}
'''


def run(cwd, *argv, status=0):
    p = subprocess.run(argv, cwd=cwd, timeout=90, stdin=subprocess.DEVNULL, capture_output=True)
    if p.returncode != status:
        raise RuntimeError(f"{argv[0]} ({cwd.name}): expected {status}, got {p.returncode}: {p.stderr[-1000:]!r}")
    return p.stdout, p.stderr


def compile_c(cwd, cc, include, units, target, sanitize):
    flags = ['-std=c11', '-pedantic-errors', '-Wall', '-Wextra', '-Werror', '-I', include]
    if sanitize:
        flags.extend(['-O1', '-g', '-fno-sanitize-recover=all', '-fsanitize=address,undefined'])
    else:
        flags.append('-O2')
    run(cwd, cc, *flags, *units, '-o', target)


programs={
'loop': entry('a=cli.args()? for i in 2 { println(json.encode(a)?) }'),
'helper': 'import { cli } from "std"\nfn Data():[str] { return ["x","y"] }\nfn main():null! { a=cli.args()? println(json.encode(a)?) println(json.encode(Data())?) return ok(null) }\n',
'conditional': entry('a=cli.args()? if (a.len()>0) println(json.encode(a)?)'),
'aliases': entry('before=cli.args()? after=before println(json.encode(after)?) println(json.encode(after)?)'),
}


def check_dispatch(root, ku, stage):
    for name, code in programs.items():
        folder = root / ('dispatch-' + name)
        folder.mkdir()
        file = folder / 'main.ku'
        file.write_text(code, encoding='utf-8')
        run(folder, ku, 'build', '--release', '--offline', file, '-o', folder / 'reference')
        run(folder, stage, 'build', file, '-o', folder / 'program')
        plan = json.loads(run(folder, stage, 'ir', file)[0])
        mode = plan['providers'][0]['unit']['mode']
        expected = 'string-array-json' if name == 'aliases' else 'linked-null'
        if mode != expected:
            raise RuntimeError(f'{name}: wrong lowering {mode}')
        for args in ([], ['空 格', '"α"', '']):
            if run(root, folder / 'reference', *args) != run(root, folder / 'program', *args):
                raise RuntimeError(f'{name}: output mismatch')
        print('dispatch', name, mode, flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("stage5", type=Path)
    p.add_argument("--ku", required=True, type=Path)
    p.add_argument("--cc", default="cc")
    p.add_argument("--child", type=Path, default=Path(__file__).resolve().parents[2] / 'apps/devtools/src/child.ku')
    p.add_argument("--sanitizers", action="store_true")
    args = p.parse_args()
    stage = args.stage5.resolve() / 'bin/ku-stage5'
    ku = args.ku.resolve()
    source = args.child.read_bytes()
    print('child.ku SHA-256', hashlib.sha256(source).hexdigest(), flush=True)
    rng = random.Random(457035)
    alphabet = '星🌐aZ\\ "汉字' + ''.join(chr(i) for i in range(1, 32))
    argv = ['本地 示例😀', '', 'a b', '--', '--help', '-1500', 'x\ny', 'C:\\x "literal"', '\b\f\r\t\n']
    inputs = [[], argv, ['single'], [''] * 64]
    for n in (2, 7, 19, 53):
        inputs.append([''.join(rng.choices(alphabet, k=rng.randrange(64))) for _ in range(n)])
    with tempfile.TemporaryDirectory(prefix='ku-strings-json-') as tmp:
        root = Path(tmp)
        for name, code in {'child': source.decode(), **cases()}.items():
            cwd = root / name
            cwd.mkdir()
            file = cwd / 'main.ku'
            file.write_bytes(code.encode('utf-8'))
            run(cwd, ku, 'build', '--offline', '--release', file, '-o', cwd / 'reference')
            run(cwd, stage, 'build', file, '--cc', args.cc, '-o', cwd / 'program')
            programs = [cwd / 'program']
            if name == 'child' or args.sanitizers:
                emit = cwd / 'emitted'
                run(cwd, stage, 'emit-c', file, '-o', emit)
                plan = json.loads((emit / 'link-plan.json').read_bytes())
                if not plan.get('string_array_types') or plan['providers'][0]['unit']['mode'] != 'string-array-json':
                    raise RuntimeError(f'{name}: missing typed [str] lowering')
                if (emit / 'include/c_cli_args.c').exists() != ('cli.args' in code):
                    raise RuntimeError(f'{name}: wrong provider selection')
                if args.sanitizers:
                    programs.append(cwd / 'sanitized')
                    compile_c(cwd, args.cc, emit / 'include', sorted(emit.glob('provider-*/unit.c')),
                              programs[-1], True)
            file.unlink()
            for vector in inputs if name == 'child' else ([argv, []] if name in ('array', 'scalar') else [argv]):
                status = int(not vector and name in ('array', 'scalar'))
                reference = run(root, cwd / 'reference', *vector, status=status)
                if name == 'child' and (reference[1] or json.loads(reference[0]) != vector):
                    raise RuntimeError('reference child did not round-trip arguments')
                for program in programs:
                    actual = run(root, program, *vector, status=status)
                    if actual != reference:
                        raise RuntimeError(f'{name}: {program.name} {actual!r} != {reference!r}')
            print('match', name, flush=True)
        check_dispatch(root, ku, stage)
        for name, code in BAD.items():
            cwd = root / name
            cwd.mkdir()
            file = cwd / 'main.ku'
            file.write_text(code, encoding='utf-8')
            for compiler in (ku, stage):
                if not run(cwd, compiler, 'check', file, status=1)[1]:
                    raise RuntimeError(f'{name}: missing rejection from {compiler}')
            print('reject', name, flush=True)
        fault = root / 'fail.c'
        fault.write_text(FAULT, encoding='utf-8')
        for sanitize in ([False, True] if args.sanitizers else [False]):
            program = root / ('asan' if sanitize else 'opt')
            compile_c(root, args.cc, root / 'child/emitted/include', [fault], program, sanitize)
            run(root, program)
        print(f'passed {1 + len(cases())} differential, {len(BAD)} rejection, {len(inputs)} argv vectors, OOM and limits')


if __name__ == '__main__':
    main()
