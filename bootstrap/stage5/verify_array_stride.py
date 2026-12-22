#!/usr/bin/env python3
"""Check constant positive strides on a strict, stable array length."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent

STOP = '''fn Stop(&fields:[str]):int {
    i=0
    while (i < fields.len()) {
        i += 2
    }
    return i
}
'''
PROGRAM = STOP + '''fn Pairs(&fields:[str]):null! {
    i=0
    while (i < fields.len()) {
        name=fields[i].clone()
        kind=fields[i+1].clone()
        println(name+":"+kind)
        i += 2
    }
    return ok(null)
}
fn main():null! {
    empty:[str]=[]
    one:[str]=["one"]
    odd:[str]=["x","y","z"]
    fields:[str]=["ptr","bytes","size","int"]
    println(Stop(empty))
    println(Stop(one))
    println(Stop(odd))
    println(Stop(fields))
    Pairs(fields)?
    ids:[int]=[7,8,9,10,11,12,13]
    k=0
    while (k < ids.len()) {
        println(ids[k])
        k=k+3
    }
    println(k)
    large=0
    while (large < ids.len()) {
        large += 9223372036854775807
    }
    println(large)
    return ok(null)
}
'''
EXPECTED = b'0\n2\n4\n4\nptr:bytes\nsize:int\n7\n10\n13\n9\n9223372036854775807\n'
# At runtime the extra element in a pair still needs a bounds check.
ODD = '''fn main():null! {
    fields:[str]=["orphan"]
    i=0
    while (i < fields.len()) {
        println(fields[i+1])
        i+=2
    }
    return ok(null)
}
'''
# A large step must not be clamped to the length. Trigger a checked
# overflow after the real loop, without a huge allocation or a fake header.
OVERFLOW = '''fn main():null! {
    fields:[int]=[1]
    i=0
    while (i < fields.len()) {
        i+=9223372036854775807
    }
    println(i+1)
    return ok(null)
}
'''
# Never execute the unproven loops even if a producer accepts one.
TRIAL = '''fn Trial(step:int):null! {
    fields:[str]=["x","y"]
    i=0
    while (i < fields.len()) {
        println(i)
        i += 2
    }
    return ok(null)
}
'''
UNPROVEN = {
    'zero': ('i += 2', 'i += 0', 'unsupported_linked_loop'),
    'reverse': ('i += 2', 'i -= 2', 'unsupported_linked_loop'),
    'dynamic': ('i += 2', 'i += step', 'unsupported_linked_loop'),
    'wrong-base': ('i += 2', 'i = step + 2', 'unsupported_linked_loop'),
    'literal-bound': ('fields.len()', '4', 'unsupported_linked_loop'),
    'offset-bound': ('fields.len()', 'fields.len()-1', 'unsupported_linked_loop'),
    'inclusive': ('i < fields', 'i <= fields', 'unsupported_linked_loop'),
    'reset': ('println(i)', 'i=0', 'linked_loop_cursor_write'),
    'nested-reset': ('println(i)', 'if (i==0) i=0', 'linked_loop_cursor_write'),
    'append': ('println(i)', 'fields=fields.push("new")', 'linked_loop_bound_write'),
    'replace': ('println(i)', 'if (i==0) fields=fields.clone()', 'linked_loop_bound_write'),
}

# No valid small array can reach INT64_MAX-1 with this zero-start stride.
# Exercise the exact generated helper and also require this call on the
# back edge of Stop, whose body contains no other addition.
GUARD = '''#include <assert.h>
#include "stop.c"
int main(void) {
    volatile int64_t limit = INT64_MAX;
    int64_t out = 0;
    assert(ku_guard_try_add(limit - 2, 2, &out) && out == INT64_MAX);
    assert(!ku_guard_try_add(limit - 1, 2, &out));
    KuProjectionString data[5] = {0};
    for (size_t n = 0; n <= 5; ++n) {
        KuGuardStringArray array = {.data=data, .len=n, .capacity=5};
        assert(@STOP@(&array) == (int64_t)(n + n % 2));
    }
    return 0;
}
'''


def driver_layout(root, args, tool, emit, run, require, sha, strict, sanitize_flags):
    # Resolve the original provider in its complete module graph. Do not
    # substitute a smaller function for the launcher's layout generator.
    work = root / 'driver'
    work.mkdir()
    shutil.copytree(args.driver / 'src', work / 'src')
    for filename in ('ku.mod', 'ku.lock'):
        shutil.copyfile(args.driver / filename, work / filename)
    entry = 'src/wrapper.ku'
    graph = run(work, args.stage / 'bin/ku-graph', entry)
    (work / 'modules.txt').write_bytes(graph)
    emit(work, args.previous, 'layout', 'unsupported_linked_loop')
    plan, code = emit(work, tool, 'layout')
    unit = json.loads(plan)
    require(unit['export']['source_name'] == 'layout', unit)
    require(re.search(rb'if \(!ku_guard_try_add\([^,]+, INT64_C\(2\),', code), 'unchecked stride')
    (work / 'layout.c').write_bytes(code)
    run(work, args.cc, *strict, '-c', 'layout.c', '-o', 'layout.o')
    # Ku literals are encoded in C. Execute the real provider and compile
    # its resulting offset assertions instead of searching for source text.
    symbol = unit['export']['symbol']
    require(re.fullmatch(r'[A-Za-z_]\w*', symbol), symbol)
    harness = r'''
#include "layout.c"
#define TEXT(s) {(uint8_t *)(s), sizeof(s)-1, 0, KU_PROJECTION_STRING_STATIC}
int main(void) {
    KuProjectionString a=TEXT("Actual"), b=TEXT("Expected");
    KuProjectionString data[] = {TEXT("first"),TEXT("int"),TEXT("second"),TEXT("char")};
    KuGuardStringArray fields={.data=data,.len=4,.capacity=4};
    KuProjectionString out = @CALL@(&a,&b,&fields);
    if (fwrite(out.ptr,1,out.len,stdout)!=out.len) return 1;
    ku_projection_string_drop(&out);
    return 0;
}
'''
    (work / 'call.c').write_text(harness.replace('@CALL@', symbol))
    options = sanitize_flags if args.sanitize else []
    run(work, args.cc, *strict, *options, 'call.c', '-o', work / 'call')
    checks = run(work, work / 'call')
    for field in (b'first', b'second'):
        require(b'offsetof(Actual, ' + field + b')' in checks, checks)
    (work / 'result.c').write_bytes(
        b'#include <stddef.h>\ntypedef struct {int first; char second;} Actual;\n' + checks)
    run(work, args.cc, *strict, '-c', 'result.c', '-o', 'result.o')
    require(sha(work / entry) == sha(args.driver / entry), 'launcher source changed')
    print('actual wrapper.layout source/object', sha(work / entry), sha(work / 'layout.o'))


def overflow(root, args, run, require):
    root.mkdir()
    source = root / 'main.ku'
    source.write_text(OVERFLOW)
    run(root, args.ku, 'build', '--offline', '--release', source, '-o', root / 'reference')
    run(root, args.stage / 'bin/ku-stage5', 'build', source, '--cc', args.cc, '-o', root / 'linked')
    for name in ['reference', 'linked']:
        result = subprocess.run([root / name], cwd=root, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=8)
        require((result.returncode, result.stdout, result.stderr) == (1, b'', b'integer overflow\n'),
                (name, result.returncode, result.stdout[:100], result.stderr[:200]))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path)
    p.add_argument('--previous', type=Path, required=True)
    p.add_argument('--ku', type=Path, required=True)
    p.add_argument('--cc', default='clang')
    p.add_argument('--tests', type=Path, default=HERE)
    p.add_argument('--driver', type=Path)
    p.add_argument('--sanitize', action='store_true')
    opts = p.parse_args()
    for key in ('stage', 'previous', 'ku', 'tests', 'driver'):
        if getattr(opts, key):
            setattr(opts, key, getattr(opts, key).resolve(strict=True))
    sys.path.insert(0, str(opts.tests))
    from verify_bool_fields import SAN, STRICT, require, sha
    from verify_bool_arrays import bounds
    from verify_finally_call import binaries, run
    from verify_int_iteration import emit
    from verify_length import BAD, VALID
    tool = opts.stage / 'bin/ku-bootstrap'
    require(__debug__ and sha(tool) != sha(opts.previous), 'need assertions and distinct producers')
    print('stage0', sha(opts.ku), 'new', sha(tool), 'previous', sha(opts.previous), flush=True)
    with tempfile.TemporaryDirectory(prefix='ku-stride-') as td:
        root = Path(td).resolve()
        source = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        for text, name in [(STOP.replace('i += 2', 'i += 1'), 'Stop'),
                           (VALID['guarded-start'], 'main')]:
            source.write_text(text)
            require(emit(root, tool, name) == emit(root, opts.previous, name),
                    ('old unit-stride plan or C changed', name))
        old_bad, old_code = BAD['wrong-stride']
        source.write_text(old_bad)
        for producer in (opts.previous, tool):
            emit(root, producer, 'main', old_code.decode())
        for name, (before, after, reason) in UNPROVEN.items():
            require(TRIAL.count(before) == 1, ('invalid fixture', name))
            source.write_text(TRIAL.replace(before, after))
            try:
                emit(root, tool, 'Trial', reason)
            except AssertionError as error:
                raise AssertionError((name, error.args)) from error
        source.write_text(STOP)
        emit(root, opts.previous, 'Stop', 'unsupported_linked_loop')
        plan, code = emit(root, tool, 'Stop')
        symbol = json.loads(plan)['export']['symbol']
        require(re.fullmatch(r'[A-Za-z_]\w*', symbol), symbol)
        require(code.count(b'if (!ku_guard_try_add(') == 1, 'step must use checked addition')
        (root / 'stop.c').write_bytes(code)
        (root / 'probe.c').write_text(GUARD.replace('@STOP@', symbol))
        for mode in (['direct', 'sanitized'] if opts.sanitize else ['direct']):
            flags = SAN if mode == 'sanitized' else []
            run(root, opts.cc, *STRICT, *flags, 'probe.c', '-o', root / mode)
            require(run(root, root / mode, seconds=8) == b'', 'unexpected guard output')
        app = root / 'app'
        app.mkdir()
        binaries(app, opts, PROGRAM, EXPECTED)
        bounds(opts, root / 'odd', ODD)
        overflow(root / 'overflow', opts, run, require)
        print('static stride, even/odd/empty, bounds, checked overflow, original inclusive '
              f'rejection, {len(UNPROVEN)} unproved loops, stable unit steps', flush=True)
        if opts.driver:
            driver_layout(root, opts, tool, emit, run, require, sha, STRICT, SAN)


if __name__ == '__main__':
    main()
