"""Cross function / direct import regressions for closed dictionary construction."""
import argparse
from pathlib import Path
import tempfile
from verify_object_growth import run


COUNT = '''fn Count(items:[str]):int {
    copied = {}
    n = 0
    for header in items {
        if (copied.get_or(header, 0) != 0) continue
        copied[header] = 1
        n += 1
    }
    return n
}
'''
IMPORT = 'import {Count} from "./lib.ku"\n'
THREE = 'fn main(){println(Count(["a","a","b"]))}\n'


def cases():
    yield 'calls', COUNT + THREE, '', b'2\n'
    yield 'module', IMPORT + THREE, COUNT, b'2\n'
    yield 'actual', IMPORT + 'fn main(){println(Count(["a","a","b","c","b","中"]))}\n', COUNT, b'4\n'
    yield 'repeated', IMPORT + 'fn main(){println(Count(["","",""])) println(Count(["B","b"]))}\n', COUNT, b'1\n2\n'
    yield 'alias', 'import lib from "./lib.ku"\nfn main(){println(lib.Count(["p","q","p"]))}\n', COUNT, b'2\n'
    yield 'helper', ('fn make(k:str):int!{o={} o[k]=4 o[k]=7 return ok(o.get_or(k,0).as_int()?)}\n'
                     'fn main():null!{println(make("x")?) return ok(null)}\n'), '', b'7\n'
    yield 'effects', ('fn show(a:[str]){m={} for x in a {if(m.get_or(x,0)==1) continue '
                      'm[x]=1 println(x)}}\nfn main(){show(["甲","乙","甲","丙"])}\n'), '', '甲\n乙\n丙\n'.encode()
    yield 'bad-key', COUNT.replace('copied[header]', 'copied[9]') + THREE, '', None
    yield 'bad-guard', COUNT.replace('!= 0','== 0').replace('copied[header] = 1', 'println(noSuchName) copied[header] = 1') + THREE, '', None
    yield 'private', (IMPORT + THREE).replace('Count', 'count'), COUNT.replace('Count', 'count'), None
    yield 'collision', IMPORT + COUNT + THREE, COUNT, None
    yield 'missing', IMPORT + THREE, COUNT.replace('Count', 'Other'), None


ERRORS = {
    'bad-key': (b'E0301', b'expected a proven string key'),
    'bad-guard': (b'E0001', b'noSuchName'),
    'private': (b'E0604', b'private module member'),
    'collision': (b'E0600', b'conflicting import declaration'),
    'missing': (b'E0604', b'missing exported function'),
}


def verify(root, stage, ku, cc, name, main, lib, expected):
    entry = root / 'main.ku'
    entry.write_text(main, encoding='utf-8')
    if lib:
        (root / 'lib.ku').write_text(lib, encoding='utf-8')
    out = root / 'app'
    if expected is None:
        code, reason = ERRORS[name]
        run(root, ku, 'check', entry, expected=1, contains=code)
        run(root, stage, 'check', entry, expected=1, contains=reason)
        run(root, stage, 'build', entry, '-o', out, expected=1, contains=reason)
        if out.exists():
            raise AssertionError('invalid program published')
        return
    reference = run(root, ku, 'run', entry)
    if reference != expected:
        raise AssertionError((reference, expected))
    run(root, stage, 'check', entry)
    run(root, stage, 'build', entry, '--cc', cc, '-o', out)
    code = root / 'c'
    run(root, stage, 'emit-c', entry, '-o', code)
    if (code / 'include/objects.h').exists():
        raise AssertionError('unexpected runtime storage for closed keys')
    sanitized = root / 'instrumented'
    run(root, cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
        '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', code / 'include',
        *sorted(code.glob('provider-*/unit.c')), '-o', sanitized)
    detached = root / '搬移 目录'
    detached.mkdir()
    entry.unlink()
    if lib:
        (root / 'lib.ku').unlink()
    for program in (out, sanitized):
        if run(detached, program.rename(detached / program.name)) != reference:
            raise AssertionError('compiled output differs')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--stage', type=Path, required=True)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    for name, *case in cases():
        with tempfile.TemporaryDirectory(prefix='ku-dict-') as tmp:
            verify(Path(tmp).resolve(), args.stage.resolve() / 'bin/ku-stage5',
                   args.ku.resolve(), args.cc, name, *case)
        print(name, 'ok', flush=True)
