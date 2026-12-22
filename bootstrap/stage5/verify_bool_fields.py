#!/usr/bin/env python3
"""Differential record bool-array checks, plus an optional real launcher provider."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
STRICT = ['-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror']
SAN = ['-fsanitize=address,undefined', '-fno-sanitize-recover=all']
HEADER = '''struct Flags { checked:[bool], ids:[int] }
'''
PROGRAM = HEADER + '''fn Snapshot(&state:Flags):Flags {
    return state.clone()
}
fn Enabled(&state:Flags,i:int):bool {
    return state.checked[i]
}
fn CopyBits(&state:Flags):Flags {
    return Flags{checked:state.checked.clone(),ids:state.ids.clone()}
}
fn main():null! {
    bits:[bool]=[false,true]
    links:[int]=[13,21]
    source=Flags{checked:bits,ids:links}
    copy=Snapshot(source)
    local:[bool]=copy.checked.clone()
    local[0]=true
    if (local[0] && !Enabled(copy,0)) println("detached")
    other=CopyBits(source)
    moved:[bool]=other.checked
    moved[1]=false
    if (!moved[1] && source.checked[1]) println("independent")
    println(other.ids[1])
    row=Flags{checked:[true,false],ids:[5]}
    row.checked=row.checked.push(row.checked[0])
    if (row.checked[2]) println(row.ids[0])
    replacement:[bool]=[false]
    row.checked=replacement
    if (!row.checked[0]) println(row.checked.len())
    empty=Flags{checked:[],ids:[]}
    if (empty.checked.len()==0 || empty.checked[0]) println("empty")
    return ok(null)
}
'''
EXPECTED = b'detached\nindependent\n21\n5\n1\nempty\n'
BOUNDS = HEADER + '''fn main():null! {
    state=Flags{checked:[false],ids:[]}
    if (state.checked[1]) println("unreachable")
    return ok(null)
}
'''
BAD = {
    'integer-constructor': ('row=Flags{checked:ids,ids:[]}', 'linked_literal_field_type'),
    'bool-constructor': ('row=Flags{checked:[],ids:bits}', 'linked_literal_field_type'),
    'mixed-literal': ('row=Flags{checked:[true,1],ids:[]}', 'linked_record_array_literal'),
    'integer-push': ('row.checked=row.checked.push(1)', 'linked_field_append'),
    'bool-push': ('row.ids=row.ids.push(true)', 'linked_field_append'),
    'integer-replacement': ('row.checked=ids', 'linked_member_rebind_type'),
    'bool-replacement': ('row.ids=bits', 'linked_member_rebind_type'),
    'integer-clone': ('bad:[int]=row.checked.clone()', 'linked_array_local'),
    'bool-clone': ('bad:[bool]=row.ids.clone()', 'linked_array_local'),
    'integer-write': ('ids[0]=row.checked[0]', 'linked_index_value'),
    'bool-index': ('println(row.ids[row.checked[0]])', 'linked_index_type'),
    'bool-view': ('NeedInt(row.checked)?', 'linked_argument_type'),
    'moved': ('next:[bool]=row.checked\n    println(row.checked.len())', 'linked_moved_member'),
}
BORROW = HEADER + '''fn Borrow(&state:Flags):null! {
    escaped:[bool]=state.checked
    println(escaped.len())
    return ok(null)
}
'''
READ_LOWERING = '''import { Lowering } from "./products_values.ku"
fn Saved(&s:Lowering, i:int):bool {
    copied:[bool]=s.checked.clone()
    return copied[i] && s.checked[i]
}
'''
FAULTS = r'''
static int64_t bits[]={0,1}, ids[]={13,21};
static void verify(void) {
    assert(calls == expected && !live);
    assert(bits[0] == 0 && bits[1] == 1 && ids[0] == 13 && ids[1] == 21);
}
int main(int argc,char **argv) {
    assert(argc == 2);
    int mode = atoi(argv[1]);
    @TYPE@ row = {{2,bits,2},{2,ids,2}};
    if (mode == 1 || mode == 2) deny = (size_t)mode;
    expected = deny ? deny : 2;
    if (mode == 3) { row.f0.capacity=1; expected=0; }
    if (mode == 4) { row.f1.data=NULL; expected=1; }
    if (mode == 5) { row=(@TYPE@){0}; expected=0; }
    assert(atexit(verify)==0);
    @TYPE@ copy = @CALL@(&row);
    assert((mode==0 || mode==5) && live==expected);
    if (mode == 0) {
        assert(copy.f0.len==2 && copy.f0.data!=bits && copy.f0.data[1]==1);
        assert(copy.f1.len==2 && copy.f1.data!=ids && copy.f1.data[0]==13);
        copy.f0.data[0]=1;
        copy.f1.data[1]=0;
    } else assert(!copy.f0.data && !copy.f1.data);
    ku_drop_@TYPE@(&copy);
    assert(!copy.f0.data && !copy.f1.data && !live);
    return 0;
}
'''


def require(result, why):
    if not result:
        raise AssertionError(why)


def sha(path):
    h = hashlib.sha256()
    with path.open('rb') as f:
        for block in iter(lambda: f.read(65536), b''):
            h.update(block)
    return h.hexdigest()


def negative(name, statement):
    prefix = '' if name.endswith('-constructor') or name == 'mixed-literal' else 'row=Flags{checked:[false],ids:[3]}'
    return HEADER + '''fn NeedInt(&ids:[int]):null! { println(ids.len()) return ok(null) }
fn Reject():null! {
    ids:[int]=[1]
    bits:[bool]=[true]
    ''' + prefix + '\n    ' + statement + '''
    return ok(null)
}
'''


def fault_trials(root, opts, plan, code, counter, run):
    export = json.loads(plan)['export']
    ty = export['signature']['result']['c_type']
    symbol = export['symbol']
    require(re.fullmatch('KuStruct_m[0-9]+_[0-9]+', ty), ty)
    require(re.fullmatch('[A-Za-z_][A-Za-z0-9_]*', symbol), symbol)
    require(code.count(b'= ku_linked_int_snapshot(') == 2, 'need two independent snapshots')
    require(code.count(b'static bool ku_linked_view_int_array_valid(') == 1, 'duplicate or missing carrier')
    require(counter.count('#include "snapshot.c"') == 1, 'allocation counter changed')
    (root / 'snapshot.c').write_bytes(code)
    (root / 'faults.c').write_text(counter + FAULTS.replace('@TYPE@', ty).replace('@CALL@', symbol))
    for flags in [[], SAN] if opts.sanitize else [[]]:
        binary = root / ('faults-san' if flags else 'faults')
        run(root, opts.cc, *STRICT, *flags, 'faults.c', '-o', binary)
        for case in range(6):
            err = b''
            if case in (1, 2):
                err = b'out of memory\n'
            if case in (3, 4):
                err = b'invalid struct array ownership\n'
            proc = subprocess.run([binary, str(case)], cwd=root, stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=8)
            require((proc.returncode, proc.stdout, proc.stderr) == (int(bool(err)), b'', err),
                    (case, proc.returncode, proc.stdout[:128], proc.stderr[:400]))


def launcher(root, opts, compiler, emit, run):
    tree = root / 'launcher'
    tree.mkdir()
    shutil.copytree(opts.driver / 'src', tree / 'src')
    for name in ['ku.mod', 'ku.lock']:
        shutil.copyfile(opts.driver / name, tree / name)
    source = 'src/products_values.ku'
    require('checked:[bool]' in (tree / source).read_text(), 'missing real Lowering.checked')
    require('v=s.pool[s.last].clone()' in (tree / source).read_text(), 'missing actual ViewAs snapshot')
    probe = tree / 'src/consumer.ku'
    probe.write_text(READ_LOWERING)
    for entry, name in [('src/consumer.ku', 'Saved'), (source, 'ViewAs')]:
        if name == 'ViewAs':
            probe.unlink()
        graph = run(tree, opts.stage / 'bin/ku-graph', entry)
        (tree / 'modules.txt').write_bytes(graph)
        emit(tree, opts.previous, name, 'unsupported_layout_type')
        plan, code = emit(tree, compiler, name)
        info = json.loads(plan)
        require(info['mode'] == 'linked-null' and info['export']['source_name'] == name, name)
        if name == 'Saved':
            require(code.count(b'= ku_linked_int_snapshot(') == 1, 'checked.clone()')
        else:
            require({'Require', 'Put'} <= {d['source_name'] for d in info['dependencies']}, 'real ViewAs dependencies')
            require(code.count(b'= ku_linked_int_snapshot(') == 2, 'Product int fields')
            require(code.count(b'if (!ku_linked_str_array_clone_strings(') == 1, 'Product string field')
        c = tree / (name + '.c')
        c.write_bytes(code)
        obj = c.with_suffix('.o')
        run(tree, opts.cc, *STRICT, '-c', c, '-o', obj)
        print('independent consumer' if name == 'Saved' else 'actual launcher provider',
              name, sha(tree / source), sha(obj), flush=True)
    require(sha(tree / source) == sha(opts.driver / source), 'launcher source changed')


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('stage', type=Path, help='candidate stage with bin/')
    cli.add_argument('--previous', type=Path, required=True, help='previous ku-bootstrap without bool fields')
    cli.add_argument('--ku', type=Path, required=True, help='reference Stage0')
    cli.add_argument('--tests', type=Path, default=HERE, help='original stage5 verifier directory')
    cli.add_argument('--driver', type=Path, help='also require the actual launcher ViewAs provider')
    cli.add_argument('--cc', default='clang')
    cli.add_argument('--sanitize', action='store_true')
    opts = cli.parse_args()
    for key in ('stage', 'previous', 'ku', 'tests', 'driver'):
        if getattr(opts, key):
            setattr(opts, key, getattr(opts, key).resolve(strict=True))
    sys.path.insert(0, str(opts.tests))
    from verify_bool_arrays import PROGRAM as LOCAL, REJECT, bounds
    from verify_finally_call import binaries, run
    from verify_int_iteration import emit
    from verify_mixed_clone import FAULTS as BASE
    tool = opts.stage / 'bin/ku-bootstrap'
    require(sha(tool) != sha(opts.previous), 'old and new producer are identical')
    print('Stage0', sha(opts.ku), 'old', sha(opts.previous), 'new', sha(tool), flush=True)
    with tempfile.TemporaryDirectory(prefix='ku-bool-fields-') as tmp:
        root = Path(tmp).resolve()
        source = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        source.write_text(LOCAL)
        require(emit(root, tool, 'main') == emit(root, opts.previous, 'main'), 'typed local plan or C changed')
        for body, reason in REJECT.values():
            source.write_text(body)
            emit(root, tool, 'main', reason)
        source.write_text(PROGRAM)
        emit(root, opts.previous, 'Snapshot', 'unsupported_layout_type')
        plan, code = emit(root, tool, 'Snapshot')
        fault_trials(root, opts, plan, code, BASE.split('static uint8_t left[]', 1)[0], run)
        for name, (statement, reason) in BAD.items():
            source.write_text(negative(name, statement))
            emit(root, tool, 'Reject', reason)
        source.write_text(BORROW)
        emit(root, tool, 'Borrow', 'linked_array_local')
        binaries(root, opts, PROGRAM, EXPECTED)
        bounds(opts, root / 'bounds', BOUNDS)
        print('boolean record snapshots, movement, bounds and int/bool separation passed', flush=True)
        if opts.driver:
            launcher(root, opts, tool, emit, run)


if __name__ == '__main__':
    main()
