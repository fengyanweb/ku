"""Pin the original reader and integer index independently, with optional C and Ku checks."""
from argparse import ArgumentParser
from hashlib import sha256
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

from copy_linked_json import INDEX_START, copy_linked_json, entry_conversions, split_bundle

OLD = '783bf61e70191c3c85e4c7fbf3e838d390db2fbc9ed6b6da69f2272b1e56ddf6'
NEW = '172e5984fe0a2b2f9ef4ad7ab3197b2662a8582d70990df89a331b637eabb7a4'
HERE = Path(__file__).resolve().parent
PROGRAM = r'''fn Read(&raw:str, at:int):null! {
    root = json.decode(raw.clone())?
    seq = root["a"]?
    row = seq[at]?
    println(row[0]?.as_int()?)
    println(row[1]?.as_str()?)
    println(seq[at]?[0]?.as_int()?)
    return ok(null)
}
fn TryRead(&raw:str, at:int):null! {
    try { Read(raw, at)? }
    catch (issue) { println(issue.code) }
    return ok(null)
}
fn main():null! {
    TryRead("{\"a\":[[1,\"x\"],[21,\"ok\"]]}", 1)?
    TryRead("{\"a\":[]}", 0)?
    TryRead("{\"a\":[[0]]}", -1)?
    TryRead("{\"a\":[null]}", 0)?
    TryRead("{\"a\":[[\"wrong\"]]}", 0)?
    TryRead("{\"a\":[[4,\"end\"]]}", 0)?
    return ok(null)
}
'''
EXPECTED = (b'21\nok\n21\nindex_out_of_bounds\nindex_out_of_bounds\nnot_an_array\n'
            b'type_mismatch\n4\nend\n4\n')


def check(condition, reason):
    if not condition:
        raise AssertionError(reason)


def verify_files(args, root):
    header = root / 'linked_json.h'
    copy_linked_json(args.backend, root)
    full = header.read_bytes()
    reader, writer = split_bundle(full)
    check(sha256(reader).hexdigest() == NEW, 'installed reader bytes changed')
    start = full.index(INDEX_START)
    end = full.index(entry_conversions(), start)
    old = reader[:start] + reader[end:]
    check(sha256(old).hexdigest() == OLD, 'unrelated reader changes')
    if args.previous:
        check(old == args.previous.read_bytes(), 'legacy comparison failed')
    if args.stage:
        installed = args.stage / 'bootstrap/stage5/runtime/linked_json.h'
        check(installed.read_bytes() == full, 'installed reader missing index extension')
    calls = set(re.findall(rb'\b(ku_lj_\w+)\s*\(', full[start:end]))
    calls.update(re.findall(rb'\b(ku_lj_\w+)\s*\(', writer))
    declared = set(re.findall(rb'^static [^;\n]*?\b(ku_lj_\w+)\(', full, re.M))
    check(calls <= declared, ('unresolved helper', calls - declared))
    repack = root / 'repack'
    repack.mkdir()
    copy_linked_json(root, repack)
    check((repack / header.name).read_bytes() == full, 'nonidentical repack')
    scratch = root / 'mutated'
    scratch.mkdir()
    for label, data in [('legacy-only', old), ('body', full.replace(b'type_mismatch', b'type_mismatcH', 1)),
                        ('index', full.replace(b'index >= 0', b'index >  0', 1)),
                        ('suffix', full[:end] + b' ' + full[end:]), ('truncation', full[:-1]),
                        ('reader-only', reader),
                        ('writer', reader + writer.replace(b'ku_lj_json_write_value', b'bad', 1)),
                        ('numeric', reader + writer.replace(b'ku_lj_dtoa_big_u64', b'bad', 1))]:
        (scratch / header.name).write_bytes(data)
        try:
            copy_linked_json(scratch, repack)
        except ValueError:
            check((repack / header.name).read_bytes() == full, 'failed copy wrote output')
        else:
            raise AssertionError(('reader corruption accepted', label))
    print('reader source, dependencies, unchanged old bytes, bundle round-trip and eight rejections passed')


def verify_c(args, root):
    out = root / 'verify-index'
    flags = ['-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror']
    if args.sanitize:
        flags.extend(['-fsanitize=address,undefined', '-fno-sanitize-recover=all'])
    subprocess.run([args.cc, *flags, '-I', root, HERE / 'verify_json_index.c', '-o', out],
                   check=True, cwd=root, timeout=90)
    subprocess.run([out], check=True, cwd=root, timeout=10)


def verify_ku(args, root):
    from verify_finally_call import binaries
    from verify_int_iteration import emit
    core = args.stage / 'bin/ku-bootstrap'
    (root / 'modules.txt').write_text('main.ku\n', encoding='utf-8')
    src = root / 'main.ku'
    src.write_text(PROGRAM, encoding='utf-8')
    plan, code = emit(root, core, 'Read')
    check(plan and b'ku_lj_value_index_result(' in code, 'missing generated integer lookup')
    src.write_text(PROGRAM.replace('row = seq[at]?', 'row = seq[true]?'), encoding='utf-8')
    emit(root, core, 'Read', 'linked_json_input')
    binaries(root, args, PROGRAM, EXPECTED)
    print('integer child, dynamic and nested projection, checked errors and parent reuse passed')


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('backend', type=Path, help='src/backend directory with c.rs')
    parser.add_argument('--previous', type=Path, help='pre-extension linked_json.h')
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--c-test', action='store_true', help='compile and execute isolated C tests')
    parser.add_argument('--sanitize', action='store_true')
    parser.add_argument('--stage', type=Path, help='installed Stage 5 root')
    parser.add_argument('--ku', type=Path, help='enable differential execution using Stage 0')
    parser.add_argument('--scratch', type=Path)
    args = parser.parse_args()
    if args.ku and not args.stage:
        parser.error('--ku requires --stage')
    if args.sanitize and not (args.c_test or args.ku):
        parser.error('--sanitize requires --c-test or --ku')
    for name in ['stage', 'ku', 'scratch']:
        path = getattr(args, name)
        if path:
            setattr(args, name, path.resolve(strict=True))
    with TemporaryDirectory(prefix='ku-index-', dir=args.scratch) as tmp:
        root = Path(tmp)
        verify_files(args, root)
        if args.c_test:
            verify_c(args, root)
        if args.ku:
            verify_ku(args, root)


if __name__ == '__main__':
    main()
