#!/usr/bin/env python3
"""Check linked str(bool) against Stage0 and the previous bootstrap producer."""
import argparse
import json
from pathlib import Path
import re
import sys
import tempfile

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent

PROGRAM = '''fn Flag(enter:bool):str {
    return str(enter)
}
fn Mark(b:bool):bool {
    println("once")
    return b
}
fn Label(count:int):str {
    return "["+str(count==0)+"]"
}
fn Blocked():bool! {
    fail "stopped"
}
fn main():null! {
    println(Flag(true))
    println(Flag(false))
    println(Label(0))
    println(Label(4))
    println(str(Mark(false)))
    values:[bool]=[false,true]
    for i in values.len() {
        println(str(!values[i]))
    }
    try {
        missing=str(Blocked()?)
        println(missing)
    } catch (issue) {
        println(issue.message)
    }
    println(str(7))
    return ok(null)
}
'''
EXPECTED = b'true\nfalse\n[true]\n[false]\nonce\nfalse\ntrue\nfalse\nstopped\n7\n'
STABLE = '''fn Number(n:int):str { return str(n) }
fn Optional(n:int|null):str { return str(n) }
fn main():null! { println("Hello Ku") return ok(null) }
'''
# These are unsupported linked conversions, not general language restrictions.
BAD = [
    'fn Reject(xs:[bool]):str { return str(xs) }',
    'fn Reject(&xs:[bool]):str { return str(xs) }',
    'fn Reject(xs:[int]):str { return str(xs) }',
    'struct Row { flag:bool }\nfn Reject(x:Row):str { return str(x) }',
]

ABI = '''#include <assert.h>
#include <string.h>
#include "flag.c"
int main(void) {
    for (int i = 0; i < 8; ++i) {
        bool on = (i % 2) != 0;
        KuProjectionString s = @FLAG@(on);
        assert(s.ptr && s.len == (on ? 4u : 5u) && s.capacity == 0u);
        assert(s.storage == KU_PROJECTION_STRING_STATIC);
        assert(!memcmp(s.ptr, on ? "true" : "false", s.len));
        ku_projection_string_drop(&s);
        assert(!s.ptr && !s.len && !s.capacity);
    }
    return 0;
}
'''


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path)
    p.add_argument('--previous', type=Path, required=True)
    p.add_argument('--ku', type=Path, required=True)
    p.add_argument('--cc', default='clang')
    p.add_argument('--tests', type=Path, default=HERE)
    p.add_argument('--sanitize', action='store_true')
    opts = p.parse_args()
    for key in ['stage', 'previous', 'ku', 'tests']:
        setattr(opts, key, getattr(opts, key).resolve(strict=True))
    sys.path.insert(0, str(opts.tests))
    from verify_bool_fields import SAN, STRICT, require, sha
    from verify_finally_call import binaries, run
    from verify_int_iteration import emit
    tool = opts.stage / 'bin/ku-bootstrap'
    require(sha(tool) != sha(opts.previous), 'same producer')
    require(__debug__, 'verification requires assertions enabled')
    print('Stage0', sha(opts.ku), 'new', sha(tool), 'previous', sha(opts.previous), flush=True)
    with tempfile.TemporaryDirectory(prefix='ku-str-bool-') as tmp:
        root = Path(tmp).resolve()
        source = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        source.write_text(STABLE)
        for name in ['main', 'Number', 'Optional']:
            require(emit(root, tool, name) == emit(root, opts.previous, name),
                    ('plan or C changed', name))
        for body in BAD:
            source.write_text(body + '\n')
            for producer in [opts.previous, tool]:
                emit(root, producer, 'Reject', 'linked_int_format')
        source.write_text(PROGRAM)
        emit(root, opts.previous, 'Flag', 'linked_int_format')
        plan, code = emit(root, tool, 'Flag')
        public = json.loads(plan)
        require(public['mode'] == 'linked-null' and not public['dependencies'], public)
        fn = public['export']
        require(fn['source_name'] == 'Flag' and re.fullmatch(r'[A-Za-z_]\w*', fn['symbol']), fn)
        sig = fn['signature']
        param, = sig['parameters']
        require(param['source_name'] == 'bool' and param['passing'] == 'value' and
                sig['result']['source_name'] == 'str' and not sig['returns_result'], sig)
        for marker in (b'ku_scalar_string_join(', b'ku_scalar_string_int(', b'malloc(', b'calloc(', b'realloc('):
            require(marker not in code, ('unexpected bool overhead', marker))
        (root / 'flag.c').write_bytes(code)
        (root / 'abi.c').write_text(ABI.replace('@FLAG@', fn['symbol']))
        for mode in (['direct', 'sanitized'] if opts.sanitize else ['direct']):
            flags = SAN if mode == 'sanitized' else []
            run(root, opts.cc, *STRICT, *flags, 'abi.c', '-o', root / mode)
            require(run(root, root / mode, seconds=8) == b'', 'unexpected ABI output')
        # Keep the project driver and source tree free of test C files.
        app = root / 'app'
        app.mkdir()
        binaries(app, opts, PROGRAM, EXPECTED)
        print('str(bool): static ABI, single evaluation, errors, Stage0 match, '
              'four non-scalar rejections, hello and integer plans/C unchanged')


if __name__ == '__main__':
    main()
