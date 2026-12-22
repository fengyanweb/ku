#!/usr/bin/env python3
"""Verify own16 linked string indexing, against the previous and Stage0 tools."""
from argparse import ArgumentParser
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent

STABLE = '''fn Entry(&xs:[str], i:int):str { return xs[i].clone() }
fn Copy(&s:str):str { return s.clone() }
fn Count(&xs:[int], i:int):int { return xs[i] }
'''
BAD = [
    ('fn Bad(&s:str):str { return s.clone()[true] }', 'linked_index_type'),
    ('fn Bad(&s:str):str { return s.clone()["0"] }', 'linked_index_type'),
    ('fn Bad():null! { text="abc" text[0]="x" return ok(null) }', 'linked_index_target'),
    ('fn Bad(text:str):str { saved=text return text[0] }', 'unavailable_linked_binding'),
]
# U+0065 followed by U+0301 must index as two scalars. Do not normalize.
TEXT = 'Aé界🙂e\u0301!'
ORIGINAL = '''fn At(&text:str, i:int):str {
    return text.clone()[i]
}
fn Repeated(&text:str):int {
    total=0
    for i in 4 {
        if (text.clone()[i] != "!") total += 1
    }
    return total
}
fn Gate(&text:str):bool {
    return text == "" || "0123456789".contains(text.clone()[0])
}
fn Once(i:int):int {
    println("once")
    return i
}
fn main():null! {
    text="@TEXT@"
    for i in text.len() { println(At(text,i)) }
    println(Repeated(text))
    println(Gate(""))
    println(Gate("7z"))
    println(Gate(text))
    println(text[Once(2)])
    println(text)
    return ok(null)
}
'''.replace('@TEXT@', TEXT)
# The original owner escape is illegal, even if its source is a temporary.
PROGRAM = ORIGINAL.replace('return text.clone()[i]', 'return text.clone()[i].clone()', 1)
VIEWS = '''fn View(&text:str, i:int):bool { return text[i] == "界" }
fn Literal():bool { return "é"[0] == "é" }
fn Combined(&text:str):str { return text.clone()[0].clone() + "!" }
'''
ESCAPES = [
    ('fn Bad(&text:str, i:int):str! { return ok(text.clone()[i]) }', 'linked_result_return'),
    ('fn Sink(value:str):str { return value }\nfn Bad(text:str):str { return Sink(text[0]) }', 'linked_view_escape'),
    ('fn See(&part:str, other:str):str { return other }\nfn Bad(text:str):str { return See(text[0], text) }', 'linked_view_move'),
]
EXPECTED = ('\n'.join(TEXT) + '\n4\ntrue\ntrue\nfalse\nonce\n界\n' + TEXT + '\n').encode()

# Instrument only allocation calls in the unchanged generated provider. The
# View points at external bytes with owned storage, so cloning really allocates.
# Never free those source bytes. Guard every cleanup, including exit(1).
PRELUDE = r'''
static uint8_t sample[] = {65,0xc3,0xa9,0xe7,0x95,0x8c,0xf0,0x9f,0x99,0x82,0,101,0xcc,0x81};
static void check_live(void) {
    assert(live == 0 && calls == expected);
    assert(sample[0] == 65 && sample[10] == 0 && sample[13] == 0x81);
}
int main(int argc, char **argv) {
    assert(argc == 2 && atexit(check_live) == 0);
    int mode = atoi(argv[1]);
    KuProjectionString source = {sample,sizeof(sample),sizeof(sample),KU_PROJECTION_STRING_OWNED};
'''
AT = r'''
    if (mode) {
        int64_t index = 3;
        if (mode <= 2) deny = (size_t)mode;
        if (mode == 3) index = -1;
        if (mode == 4) index = 7; /* scalar length, still below byte length */
        if (mode == 5) index = INT64_MAX;
        if (mode == 6) index = INT64_MIN;
        if (mode == 7) { source = (KuProjectionString){0}; index = 0; }
        expected = mode == 7 ? 0 : (mode == 2 ? 2 : 1);
        (void)@FN@(&source, index);
        abort();
    }
    const size_t offsets[] = {0,1,3,6,10,11,12,14};
    for (int i=0; i<7; ++i) {
        expected += 2;
        size_t length = offsets[i+1] - offsets[i];
        KuProjectionString got = @FN@(&source, i);
        assert(live == 1 && calls == expected && got.ptr == owned[0]);
        assert(got.storage == KU_PROJECTION_STRING_OWNED && got.capacity == length && got.len == length);
        assert(memcmp(got.ptr, sample + offsets[i], length) == 0);
        got.ptr[0] ^= 1u;
        assert(got.ptr[0] != sample[offsets[i]]);
        ku_projection_string_drop(&got);
        assert(!live && !got.ptr);
        KuProjectionString constant = {sample,sizeof(sample),0,KU_PROJECTION_STRING_STATIC};
        KuProjectionString literal = @FN@(&constant, i);
        assert(!live && calls == expected && literal.ptr == sample + offsets[i]);
        assert(literal.storage == KU_PROJECTION_STRING_STATIC && literal.len == length);
        ku_projection_string_drop(&literal);
        assert(!live && !literal.ptr);
    }
    return 0;
}
'''
REPEAT = r'''
    deny = (size_t)mode;
    expected = deny ? deny : 4;
    int64_t got = @FN@(&source);
    assert(!deny && !live && got == 4 && calls == expected);
    return 0;
}
'''


def faults(root, args, name, unit, base, run, require, strict, san):
    plan, code = unit
    symbol = json.loads(plan)['export']['symbol']
    require(re.fullmatch(r'[a-zA-Z_]\w*', symbol), symbol)
    prefix = base.split('static uint8_t left[]', 1)[0]
    require(prefix.count('#include "snapshot.c"') == 1 and 'int main(' not in prefix,
            'unexpected allocation counter prefix')
    source = prefix + PRELUDE + (AT if name == 'At' else REPEAT).replace('@FN@', symbol)
    (root/'snapshot.c').write_bytes(code)
    (root/'probe.c').write_text(source, encoding='utf-8')
    for flags in ([[], san] if args.sanitize else [[]]):
        binary = root / (name + ('-san' if flags else '-owner'))
        run(root, args.cc, *strict, *flags, 'probe.c', '-o', binary)
        for case in range(8 if name == 'At' else 5):
            expected = b''
            if case:
                expected = b'out of memory\n'
                if name == 'At' and case >= 3:
                    expected = b'string index out of bounds\n'
            done = subprocess.run([binary, str(case)], cwd=root, input=b'', capture_output=True, timeout=8)
            require((done.returncode, done.stdout, done.stderr) == (int(bool(expected)), b'', expected),
                    (name, flags, case, done.returncode, done.stdout[:100], done.stderr[:500]))


def identifier(root, args, tool, emit, require, run, strict):
    d = root/'driver'
    d.mkdir()
    shutil.copytree(args.driver/'src', d/'src')
    for name in ('ku.mod','ku.lock'):
        shutil.copyfile(args.driver/name, d/name)
    entry = 'src/common.ku'
    require('text.clone()[0]' in (d/entry).read_text(encoding='utf-8'), 'launcher changed')
    paths = run(d, args.stage/'bin/ku-graph', entry)
    (d/'modules.txt').write_bytes(paths)
    emit(d, args.previous, 'Identifier', 'linked_index_type')
    plan, code = emit(d, tool, 'Identifier')
    require(json.loads(plan)['export']['source_name'] == 'Identifier' and b'ku_at_text' in code,
            'real Identifier did not select string indexing')
    if not args.core_only:
        (d/'identifier.c').write_bytes(code)
        run(d, args.cc, *strict, '-c', 'identifier.c', '-o', 'identifier.o')
    print('real Identifier verified', flush=True)


def main():
    p = ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path)
    p.add_argument('--previous', required=True, type=Path)
    p.add_argument('--tests', default=HERE, type=Path)
    p.add_argument('--driver', type=Path)
    p.add_argument('--ku', type=Path)
    p.add_argument('--cc', default='clang')
    p.add_argument('--sanitize', action='store_true')
    p.add_argument('--core-only', action='store_true')
    args = p.parse_args()
    if not args.core_only and not args.ku:
        p.error('--ku required unless --core-only')
    if args.core_only and args.sanitize:
        p.error('--sanitize needs a full run')
    for key in ('stage','previous','tests','driver','ku'):
        if getattr(args, key):
            setattr(args, key, getattr(args,key).resolve(strict=True))
    sys.path.insert(0, str(args.tests))
    from verify_bool_fields import require, sha, STRICT, SAN
    from verify_int_iteration import emit
    from verify_finally_call import binaries, run
    from verify_mixed_clone import FAULTS
    tool = args.stage/'bin/ku-bootstrap'
    require(__debug__ and sha(tool) != sha(args.previous), 'require assertions and distinct producers')
    print('new', sha(tool), 'old', sha(args.previous), flush=True)
    with TemporaryDirectory(prefix='ku-char-') as temp:
        root = Path(temp).resolve()
        (root/'modules.txt').write_bytes(b'main.ku\n')
        source = root/'main.ku'
        source.write_text(STABLE, encoding='utf-8')
        for name in ('Entry', 'Copy', 'Count'):
            require(emit(root, tool, name) == emit(root, args.previous, name),
                    ('existing output changed', name))
        for body, why in BAD:
            source.write_text(body + '\n', encoding='utf-8')
            for producer in [args.previous,tool]:
                emit(root, producer, 'Bad', why)
        source.write_text(ORIGINAL, encoding='utf-8')
        emit(root, tool, 'At', 'linked_value_return')
        if args.ku:
            proc = subprocess.run([args.ku, 'check', source], cwd=root, input=b'',
                                  capture_output=True, timeout=30)
            message = proc.stderr + proc.stdout
            require(proc.returncode in (1, 2) and b'E0001' in message and
                    b'cannot move an owned value out of an array by indexing' in message and
                    b'.clone()' in message, ('oracle missed unchecked escape', message[:640]))
        for body, why in ESCAPES:
            source.write_text(body + '\n', encoding='utf-8')
            emit(root, tool, 'Bad', why)
        source.write_text(VIEWS, encoding='utf-8')
        for name in ('View', 'Literal', 'Combined'):
            _, code = emit(root, tool, name)
            require(b'ku_at_text' in code, ('index not emitted', name))
            if name == 'Combined':
                require(b'ku_scalar_string_join(' in code, 'missing real concatenation')
            else:
                require(b'malloc(' not in code and b'ku_scalar_string_join(' not in code,
                        ('unexpected allocation in pure index', name))
            if not args.core_only:
                f = root/(name+'.c')
                f.write_bytes(code)
                run(root, args.cc, *STRICT, '-c', f, '-o', root/(name+'.o'))
        source.write_text(PROGRAM, encoding='utf-8')
        for name in ('At', 'Repeated', 'Gate'):
            emit(root, args.previous, name, 'linked_index_type')
            unit = emit(root, tool, name)
            require(b'ku_at_text' in unit[1] and b'string index out of bounds' in unit[1]
                    and b'ku_scalar_string_join(' not in unit[1], name)
            if not args.core_only and name != 'Gate':
                faults(root, args, name, unit, FAULTS, run, require, STRICT, SAN)
        if args.driver:
            identifier(root, args, tool, emit, require, run, STRICT)
        if not args.core_only:
            require(run(root, args.ku, 'run', source) == EXPECTED, 'interpreter mismatch')
            binaries(root, args, PROGRAM, EXPECTED)
    print('PASS string index' + (' emit only' if args.core_only else ' ABI, cleanup, runtime and Stage0 parity'))


if __name__ == '__main__':
    main()
