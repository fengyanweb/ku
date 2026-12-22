#!/usr/bin/env python3
"""Exercise bool-array transfers, typed plans and checked returns across provider boundaries."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent

PROGRAM = '''fn First(&bits:[bool]):bool {
    return bits.len() != 0 && bits[0]
}
fn Snapshot(&bits:[bool]):[bool] {
    return bits.clone()
}
fn Keep(bits:[bool]):[bool] {
    return bits
}
fn Checked(bits:[bool], stop:bool):[bool]! {
    if (stop) fail "stopped"
    return ok(bits)
}
fn Forward(bits:[bool], stop:bool):[bool]! {
    return Checked(bits,stop)
}
fn Attempt():null! {
    source:[bool]=[false,true]
    lost:[bool]=Forward(source,true)?
    println(lost.len())
    return ok(null)
}
fn main():null! {
    bits:[bool]=[true,false]
    if (First(bits)) println("view")
    local:[bool]=Snapshot(bits)
    local[0]=false
    if (First(bits) && !First(local)) println("detached")
    moved:[bool]=Keep(local)
    moved=moved.push(true)
    delivered:[bool]=Forward(moved,false)?
    if (!delivered[0] && !delivered[1] && delivered[2]) println(delivered.len())
    empty:[bool]=[]
    if (!First(empty)) println("empty")
    received:[bool]=Forward(empty,false)?
    println(received.len())
    try { Attempt()? }
    catch (problem) { println(problem.message) }
    println(bits.len())
    return ok(null)
}
'''
EXPECTED = b'view\ndetached\n3\nempty\n0\nstopped\n2\n'

STABLE = '''fn Inspect(&items:[int]):int { return items.len() }
fn Keep(items:[int]):[int] { return items }
fn Checked(items:[int]):[int]! { return ok(items) }
fn Forward(items:[int]):[int]! { return Checked(items) }
'''

# Each invalid module has exactly one source of type or ownership disagreement.
# Pin diagnostics so a generic refusal of boolean arrays cannot count as success.
BAD = {
    'return-borrow': ('fn Bad(&src:[bool]):[bool] { return src }', 'linked_value_return'),
    'checked-borrow': ('fn Bad(&src:[bool]):[bool]! { return ok(src) }', 'linked_result_return'),
    'move-view': ('''fn Own(xs:[bool]):[bool] { return xs }
fn Bad(&src:[bool]):[bool] { return Own(src) }''', 'linked_argument_type'),
    'double-move': ('''fn Own(xs:[bool]):[bool] { return xs }
fn Bad(src:[bool]):null! {
    dest:[bool]=Own(src)
    println(src.len())
    return ok(null)
}''', 'unavailable_linked_binding'),
    'move-after-borrow': ('''fn Use(&loan:[bool],taken:[bool]):null! { return ok(null) }
fn Bad(src:[bool]):null! { Use(src,src)?; return ok(null) }''', 'linked_view_move'),
    'view-stored': ('''fn Bad(&bits:[bool]):null! {
    taken:[bool]=bits
    return ok(null)
}''', 'linked_array_local'),
}
for src, dst in [('int', 'bool'), ('bool', 'int')]:
    BAD.update({
        f'{src}-as-{dst}-owner': (f'''fn Take(items:[{dst}]):null! {{ return ok(null) }}
fn Bad(s:[{src}]):null! {{ Take(s)?; return ok(null) }}''', 'linked_argument_type'),
        f'{src}-as-{dst}-view': (f'''fn Read(&items:[{dst}]):null! {{ return ok(null) }}
fn Bad(s:[{src}]):null! {{ Read(s)?; return ok(null) }}''', 'linked_argument_type'),
        f'{src}-as-{dst}-loan': (f'''fn Read(&items:[{dst}]):null! {{ return ok(null) }}
fn Bad(&s:[{src}]):null! {{ Read(s)?; return ok(null) }}''', 'linked_argument_type'),
        f'{src}-as-{dst}-result': (f'fn Bad(s:[{src}]):[{dst}] {{ return s }}', 'linked_value_return'),
        f'{src}-as-{dst}-checked': (f'fn Bad(s:[{src}]):[{dst}]! {{ return ok(s) }}', 'linked_result_return'),
        f'{src}-as-{dst}-forward': (f'''fn Next(src:[{src}]):[{src}]! {{ return ok(src) }}
fn Bad(s:[{src}]):[{dst}]! {{ return Next(s) }}''', 'linked_tail_result'),
        f'{src}-as-{dst}-assign': (f'''fn Next(src:[{src}]):[{src}]! {{ return ok(src) }}
fn Bad(s:[{src}]):null! {{ bad:[{dst}]=Next(s)?; return ok(null) }}''', 'linked_array_local'),
    })

BOUNDS = '''fn Read(&xs:[bool],i:int):bool { return xs[i] }
fn main():null! {
    src:[bool]=[true]
    if (Read(src,1)) println("unreachable")
    return ok(null)
}
'''

# The ABI reuses int64_t storage. Assignment of the header must not allocate,
# copy or free the caller's buffer. Invalid input is released before exit.
OWNERSHIP = r'''
#include <assert.h>
#include <stdint.h>
#include <stdlib.h>
static int64_t *live;
static size_t released;
static void track_free(void *p) {
    if (p) {
        assert(p == live);
        live = NULL;
        ++released;
    }
    free(p);
}
#define free track_free
#include "keep.c"
#undef free
static void verify(void) {
    assert(!live && released == 1);
}
int main(int argc, char **argv) {
    (void)argv;
    live = malloc(2 * sizeof(*live));
    assert(live != NULL && atexit(verify) == 0);
    live[0] = 1;
    live[1] = 0;
    KuArrayInt original = {2, live, argc > 1 ? 1u : 2u};
    KuArrayInt result = @SYMBOL@(original);
    assert(argc == 1 && !released && live && result.data == live);
    assert(result.len == 2 && result.capacity == 2 && result.data[0] && !result.data[1]);
    track_free(result.data);
    return 0;
}
'''


def require(ok, detail):
    if not ok:
        raise AssertionError(detail)


def array(passing='value', checked=False):
    carrier = 'const KuArrayInt*' if passing == 'view' else 'KuArrayInt'
    if checked:
        carrier = 'KuBootstrapResult_' + carrier
    return dict(kind='BuiltinArray', source_name='bool', node=0,
                source_path=None, passing=passing, c_type=carrier)


def signature(plan, name):
    unit = json.loads(plan)
    export = unit['export']
    require(unit['mode'] == 'linked-null' and export['source_name'] == name, export)
    sig = export['signature']
    view = name in ('First', 'Snapshot')
    checked = name in ('Checked', 'Forward')
    require(sig['returns_result'] is checked, (name, sig))
    require(len(sig['parameters']) == 1 + int(checked), (name, sig))
    require(sig['parameters'][0] == array('view' if view else 'value'), (name, sig))
    if checked:
        flag = sig['parameters'][1]
        require((flag['kind'], flag['source_name'], flag['passing']) ==
                ('Builtin', 'bool', 'value'), (name, flag))
    result = sig['result']
    if name == 'First':
        require((result['kind'], result['source_name'], result['passing']) ==
                ('Builtin', 'bool', 'value'), (name, result))
    else:
        require(result == array(checked=checked), (name, result))
    return unit


def owner_probe(root, opts, unit, code, run):
    symbol = unit['export']['symbol']
    require(re.fullmatch('[A-Za-z_][A-Za-z0-9_]*', symbol), symbol)
    require(b'= ku_linked_int_snapshot(' not in code, 'implicit array clone')
    (root / 'keep.c').write_bytes(code)
    (root / 'owner.c').write_text(OWNERSHIP.replace('@SYMBOL@', symbol))
    flags = ['-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors']
    for mode in (['normal', 'san'] if opts.sanitize else ['normal']):
        binary = root / mode
        extra = ['-fsanitize=address,undefined', '-fno-sanitize-recover=all'] if mode == 'san' else []
        run(root, opts.cc, *flags, *extra, 'owner.c', '-o', binary)
        require(run(root, binary, seconds=8) == b'', mode)
        r = subprocess.run([binary, 'bad-capacity'], cwd=root, stdin=subprocess.DEVNULL,
                           capture_output=True, timeout=8)
        require((r.returncode, r.stdout, r.stderr) == (1, b'', b'invalid struct array ownership\n'),
                (mode, r.returncode, r.stdout[:128], r.stderr[:400]))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path)
    p.add_argument('--previous', type=Path, required=True, help='old ku-bootstrap executable')
    p.add_argument('--ku', type=Path, required=True, help='Rust Stage0 executable')
    p.add_argument('--tests', type=Path, default=HERE, help='directory of existing stage5 verifiers')
    p.add_argument('--cc', default='clang')
    p.add_argument('--sanitize', action='store_true')
    opts = p.parse_args()
    for key in ('stage', 'previous', 'ku', 'tests'):
        setattr(opts, key, getattr(opts, key).resolve(strict=True))
    sys.path.insert(0, str(opts.tests))
    from verify_bool_arrays import bounds
    from verify_bool_fields import PROGRAM as FIELDS
    from verify_int_iteration import emit
    from verify_finally_call import binaries, run
    core = opts.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-bool-abi-') as tmp:
        root = Path(tmp).resolve()
        source = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        for data, names in [(STABLE, ['Inspect', 'Keep', 'Checked', 'Forward']),
                            (FIELDS, ['Enabled', 'Snapshot', 'main'])]:
            source.write_text(data)
            for name in names:
                require(emit(root, core, name) == emit(root, opts.previous, name),
                        ('existing plan or C changed', name))
        source.write_text(PROGRAM)
        emit(root, opts.previous, 'First', 'linked_entry_view')
        emit(root, opts.previous, 'Keep', 'linked_owned_array_type')
        signatures = {}
        for name in ('First', 'Snapshot', 'Keep', 'Checked', 'Forward'):
            plan, code = emit(root, core, name)
            unit = signature(plan, name)
            signatures[name] = unit['export']['signature']
            if name == 'Keep':
                owner_probe(root, opts, unit, code, run)
            if name == 'Snapshot':
                require(code.count(b'= ku_linked_int_snapshot(') == 1, 'expected one explicit clone')
            if name == 'Forward':
                target, = unit['dependencies']
                require(target['source_name'] == 'Checked' and
                        target['signature'] == signatures['Checked'], target)
        doc = json.loads(emit(root, core, 'main')[0])
        deps = {d['source_name']: d['signature'] for d in doc['dependencies']}
        for name in ('First', 'Snapshot', 'Keep', 'Forward'):
            require(deps.get(name) == signatures[name], ('caller/provider mismatch', name, deps))
        for name, (data, reason) in BAD.items():
            source.write_text(data + '\n')
            try:
                emit(root, core, 'Bad', reason)
            except AssertionError as problem:
                raise AssertionError((name, problem.args)) from problem
        binaries(root, opts, PROGRAM, EXPECTED)
        bounds(opts, root / 'bounds', BOUNDS)
        # A same-storage int array must never silently satisfy a bool formal.
        literals = root / 'contextual'
        literals.mkdir()
        binaries(literals, opts, '''fn Flags(): [bool] { return [true,false] }
fn Take(bits:[bool]):bool { return bits[0] }
fn Read(&bits:[bool]):int { return bits.len() }
fn main():null! {
    if (Take(Flags())) println("return")
    if (Take([true])) println("argument")
    println(Read([]))
    return ok(null)
}
''', b'return\nargument\n0\n')
        print('bool-array plans, move identity, view, explicit clone, checked success/failure, '
              f'bounds, {len(BAD)} semantic rejections, prior int/record plans and C unchanged')


if __name__ == '__main__':
    main()
