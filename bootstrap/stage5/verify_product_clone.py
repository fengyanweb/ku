#!/usr/bin/env python3
"""Check the old negative case unchanged, then compare real Stage0 and linked programs."""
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
ORIGINAL = 'e5e89c73d5598e4c2a0d035727893ff100d34763681eebebc56040d55604cab2'
STRICT = ['-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror']
SAN = ['-fsanitize=address,undefined', '-fno-sanitize-recover=all']
MAIN = '''import { Nested, Unsupported } from "./record.ku"

fn main():null! {
    tags:[str]=[]
    tags=tags.push("ea"+"st")
    tags=tags.push("南")
    ids:[int]=[13,21]
    row=Nested{tags:tags,indices:ids,title:"ca"+"t"}
    independent=Unsupported(row)
    println(independent.tags[0])
    println(row.tags[1])
    println(independent.indices[1])
    println(row.indices[0])
    println(independent.title)
    println(row.title)
    return ok(null)
}
'''
EXPECTED = 'east\n南\n21\n13\ncat\ncat\n'.encode()
OTHER = '''struct Part { name:str }
struct Outer { ids:[int], part:Part }
fn StillNested(&row:Outer):Outer { return row.clone() }
'''
ARRAYS = '''struct Arrays { head:[str], ids:[int], tail:[str] }
fn PickArrays(&rows:[Arrays]):Arrays { return rows[0].clone() }
'''

# Reuse the original, pinned test's C malloc/free accounting and snapshot.c include.
TRIALS = r'''
static uint8_t a[] = {65,0,66}, b[] = {67,68}, title[] = {90};
static int64_t ids[] = {13,21};
static void verify(void) {
    assert(calls == expected && !live);
    assert(a[0] == 65 && a[1] == 0 && a[2] == 66);
    assert(b[0] == 67 && title[0] == 90 && ids[0] == 13 && ids[1] == 21);
}
int main(int argc, char **argv) {
    assert(argc == 2);
    int mode = atoi(argv[1]);
    KuProjectionString tags[] = {
        {a,3,3,KU_PROJECTION_STRING_OWNED}, {b,2,2,KU_PROJECTION_STRING_OWNED}
    };
    @TYPE@ original = {
        .f0 = {.len=2,.capacity=2,.data=tags},
        .f1 = {.len=2,.capacity=2,.data=ids},
        .f2 = {title,1,1,KU_PROJECTION_STRING_OWNED}
    };
    if (mode >= 1 && mode <= 5) deny = (size_t)mode;
    expected = deny ? deny : 5;
    if (mode >= 6 && mode <= 11) expected = 0;
    if (mode == 6) original.f0.capacity = 1;
    if (mode == 7) original.f0.data = NULL;
    if (mode == 8) original.f0.capacity = SIZE_MAX;
    if (mode == 9) tags[1].ptr = NULL;
    if (mode == 10) tags[1].storage = 3;
    if (mode == 11) tags[1].capacity = 1;
    if (mode == 12) { original.f1.capacity = 1; expected = 3; }
    if (mode == 13) { original.f2.ptr = NULL; expected = 4; }
    if (mode == 14) {
        original.f0 = (KuGuardStringArray){0};
        original.f1 = (KuArrayInt){0};
        original.f2 = (KuProjectionString){title,1,0,KU_PROJECTION_STRING_STATIC};
        expected = 0;
    }
    if (mode == 15) {
        original.f0.capacity = 0;
        tags[1] = (KuProjectionString){b,2,0,KU_PROJECTION_STRING_STATIC};
        expected = 4;
    }
    assert(atexit(verify) == 0);
    @TYPE@ copy = @CALL@(&original);
    assert(mode == 0 || mode == 14 || mode == 15);
    assert(live == expected && copy.f2.len == 1 && copy.f2.ptr[0] == 90);
    if (mode == 14) {
        assert(copy.f2.ptr == title && !copy.f0.data && !copy.f1.data);
    } else {
        assert(copy.f0.data != tags && copy.f0.len == 2 && copy.f0.capacity >= 2);
        assert(copy.f0.data[0].ptr != a && copy.f0.data[0].len == 3);
        assert(memcmp(copy.f0.data[0].ptr, a, 3) == 0);
        assert(copy.f0.data[1].len == 2 && memcmp(copy.f0.data[1].ptr, b, 2) == 0);
        assert((copy.f0.data[1].ptr == b) == (mode == 15));
        assert(copy.f1.data != ids && copy.f1.len == 2 && copy.f1.data[1] == 21);
        assert(copy.f2.ptr != title);
        copy.f0.data[0].ptr[0] = 0;
        if (mode == 0) copy.f0.data[1].ptr[0] = 0;
        copy.f1.data[1] = 0;
        copy.f2.ptr[0] = 0;
    }
    ku_drop_@TYPE@(&copy);
    assert(!copy.f0.data && !copy.f1.data && !copy.f2.ptr && !live);
    return 0;
}
'''


def sha(path):
    result = hashlib.sha256()
    with path.open('rb') as f:
        for block in iter(lambda: f.read(65536), b''):
            result.update(block)
    return result.hexdigest()


def require(ok, detail):
    if not ok:
        raise AssertionError(detail)


def faults(root, args, meta, code, prefix, run):
    export = json.loads(meta)['export']
    ty = export['signature']['result']['c_type']
    symbol = export['symbol']
    require(re.fullmatch('KuStruct_m[0-9]+_[0-9]+', ty), ty)
    require(re.fullmatch('[A-Za-z_][A-Za-z0-9_]*', symbol), symbol)
    require(prefix.count('#include "snapshot.c"') == 1, 'unexpected historical C harness')
    (root / 'snapshot.c').write_bytes(code)
    trials = root / 'trials.c'
    trials.write_text(prefix + TRIALS.replace('@TYPE@', ty).replace('@CALL@', symbol))
    for flags in [[], SAN] if args.sanitize else [[]]:
        exe = root / ('asan' if flags else 'strict')
        run(root, args.cc, *STRICT, *flags, trials, '-o', exe)
        for mode in range(16):
            error = b''
            if 1 <= mode <= 5:
                error = b'out of memory\n'
            elif 6 <= mode <= 12:
                error = b'invalid array view\n'
            elif mode == 13:
                error = b'invalid struct view\n'
            p = subprocess.run([exe, str(mode)], cwd=root, stdin=subprocess.DEVNULL,
                               capture_output=True, timeout=8)
            require((p.returncode, p.stdout, p.stderr) == (int(bool(error)), b'', error),
                    (mode, p.returncode, p.stdout, p.stderr[:512]))


def app(root, args, source, run):
    # Stage0 sees the original file byte-for-byte. The entry lives in a separate module.
    directory = root / 'application'
    directory.mkdir()
    original = directory / 'record.ku'
    original.write_bytes(source)
    entry = directory / 'main.ku'
    entry.write_text(MAIN, encoding='utf-8')
    detached = root / 'bin'
    detached.mkdir()
    reference = detached / 'stage0'
    run(directory, args.ku, 'build', '--offline', '--release', entry, '-o', reference)
    require(run(detached, reference, seconds=8) == EXPECTED, 'Stage0 executable')
    require(original.read_bytes() == source, 'Stage0 changed input')
    print('Stage0 accepted and ran exact historical module', sha(original), flush=True)
    if args.baseline:
        return
    tool = args.stage / 'bin/ku-stage5'
    linked = detached / 'stage5'
    run(directory, tool, 'check', entry)
    run(directory, tool, 'build', entry, '--cc', args.cc, '-o', linked)
    outputs = [linked]
    if args.sanitize:
        emitted = root / 'emitted'
        run(directory, tool, 'emit-c', entry, '-o', emitted)
        units = sorted(emitted.glob('provider-*/unit.c'))
        require(len(units) >= 2, 'missing linked providers')
        sanitized = detached / 'sanitized'
        run(directory, args.cc, *STRICT, *SAN, '-I', emitted / 'include', *units, '-o', sanitized)
        outputs.append(sanitized)
    require(original.read_bytes() == source and entry.read_bytes() == MAIN.encode(), 'source changed')
    original.rename(directory / 'record.saved')
    entry.rename(directory / 'main.saved')
    for exe in [reference, *outputs]:
        require(run(detached, exe, seconds=8) == EXPECTED, exe)


def launcher(root, args, tool, emit, run):
    folder = root / 'actual-driver'
    folder.mkdir()
    shutil.copytree(args.driver / 'src', folder / 'src')
    for name in ('ku.mod', 'ku.lock'):
        shutil.copyfile(args.driver / name, folder / name)
    entry = 'src/products_values.ku'
    require(b'v=s.pool[s.last].clone()' in (folder / entry).read_bytes(), entry)
    # This independent consumer imports the unedited Product definition. It is
    # deliberately outside the launcher and is never counted as a launcher build.
    probe = folder / 'src/product_probe.ku'
    probe.write_text('''import { Product } from "./products_values.ku"
fn CopyProduct(&pool:[Product], index:int):Product {
    return pool[index].clone()
}
''')
    graph_tool = args.stage / 'bin/ku-graph'
    (folder / 'modules.txt').write_bytes(run(folder, graph_tool, probe.relative_to(folder).as_posix()))
    emit(folder, args.previous, 'CopyProduct', 'linked_nested_array_clone')
    plan, code = emit(folder, tool, 'CopyProduct')
    require(json.loads(plan)['mode'] == 'linked-null', 'Product plan')
    require(code.count(b'if (!ku_linked_str_array_clone_strings(') == 1, 'Product string array')
    require(code.count(b'= ku_linked_int_snapshot(') == 2, 'Product integer arrays')
    (folder / 'copy.c').write_bytes(code)
    run(folder, args.cc, *STRICT, '-c', 'copy.c', '-o', 'copy.o')
    require(sha(folder / entry) == sha(args.driver / entry), 'launcher source changed')
    print('Independent consumer of unchanged Product', sha(folder / entry), sha(folder / 'copy.o'), flush=True)
    if args.view_as:
        # Strict additional goal: requires Lowering.checked:[bool] field support.
        probe.unlink()
        (folder / 'modules.txt').write_bytes(run(folder, graph_tool, entry))
        plan, code = emit(folder, tool, 'ViewAs')
        require(json.loads(plan)['mode'] == 'linked-null', 'ViewAs plan')
        require(code.count(b'if (!ku_linked_str_array_clone_strings(') == 1, 'ViewAs string array')
        require(code.count(b'= ku_linked_int_snapshot(') == 2, 'ViewAs integer arrays')
        (folder / 'view.c').write_bytes(code)
        run(folder, args.cc, *STRICT, '-c', 'view.c', '-o', 'view.o')
        print('Launcher ViewAs strict object', sha(folder / 'view.o'))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path, nargs='?', help='new stage5 installation with bin/')
    parser.add_argument('--baseline', action='store_true', help='only establish the old rejection and the independent Stage0 result')
    parser.add_argument('--previous', type=Path, required=True, help='previous ku-bootstrap, before this change')
    parser.add_argument('--ku', type=Path, required=True, help='official Stage0 executable')
    parser.add_argument('--tests', type=Path, default=HERE, help='directory containing unchanged verify_mixed_clone.py')
    parser.add_argument('--driver', type=Path, help='also check an independent import of the real Product record')
    parser.add_argument('--view-as', action='store_true', help='require the original launcher ViewAs provider too')
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    if args.baseline == bool(args.stage) or (args.baseline and (args.driver or args.sanitize)):
        parser.error('supply a new stage, or --baseline alone with --previous, --ku and --tests')
    if args.view_as and not args.driver:
        parser.error('--view-as requires --driver')
    for key in ['stage', 'previous', 'ku', 'tests', 'driver']:
        if getattr(args, key):
            setattr(args, key, getattr(args, key).resolve(strict=True))
    require(sha(args.tests / 'verify_mixed_clone.py') == ORIGINAL, 'historical regression changed')
    sys.path.insert(0, str(args.tests))
    from verify_mixed_clone import FAULTS, NEGATIVE, PROGRAM, STABLE, emit, run
    source, rejection = NEGATIVE['Unsupported']
    raw = source.encode()
    print('old', sha(args.previous), 'Stage0', sha(args.ku), flush=True)
    with tempfile.TemporaryDirectory(prefix='ku-product-clone-') as tmp:
        root = Path(tmp).resolve()
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        path = root / 'main.ku'
        path.write_bytes(raw)
        emit(root, args.previous, 'Unsupported', rejection)
        print('historical producer rejected both modes', rejection, sha(path), flush=True)
        app(root, args, raw, run)
        if args.baseline:
            print('Baseline only. No candidate was exercised.')
            return
        tool = args.stage / 'bin/ku-bootstrap'
        require(sha(tool) != sha(args.previous), 'same previous and new producer')
        print('new', sha(tool), flush=True)
        plan, code = emit(root, tool, 'Unsupported')
        require(code.count(b'if (!ku_linked_str_array_clone_strings(') == 1, 'array snapshot count')
        require(code.count(b'= ku_linked_int_snapshot(') == 1, 'integer snapshot count')
        faults(root, args, plan, code, FAULTS.split('static uint8_t left[]', 1)[0], run)
        for body, names in [(STABLE, ['Integers', 'Text', 'Scalars', 'Strings']),
                            (PROGRAM, ['Snapshot', 'Pick'])]:
            path.write_text(body)
            for name in names:
                require(emit(root, tool, name) == emit(root, args.previous, name), ('changed plan or C', name))
        for name, (body, error) in [('Consumed', NEGATIVE['Consumed']),
                                    ('StillNested', (OTHER, 'linked_nested_array_clone'))]:
            path.write_text(body)
            for compiler in (args.previous, tool):
                emit(root, compiler, name, error)
        path.write_text(ARRAYS)
        emit(root, args.previous, 'PickArrays', rejection)
        _, code = emit(root, tool, 'PickArrays')
        require(code.count(b'if (!ku_linked_str_array_clone_strings(') == 2, 'multiple array fields')
        (root / 'arrays.c').write_bytes(code)
        run(root, args.cc, *STRICT, '-c', 'arrays.c', '-o', 'arrays.o')
        print('Mixed array snapshots, unchanged ABI, failure paths and isolated executables passed', flush=True)
        if args.driver:
            launcher(root, args, tool, emit, run)


if __name__ == '__main__':
    main()
