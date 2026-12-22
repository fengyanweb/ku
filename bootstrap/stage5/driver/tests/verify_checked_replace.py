"""Check borrowed string replacement, ownership and fallible return paths."""
import argparse
from pathlib import Path
import tempfile
from verify_slice import run, source

GOOD = {
    'fallible': (source('s="a!b!" t=s.replace("!","?") println(t) println(s)'), 'a?b?\na!b!\n', ''),
    'utf8': (source('s="字🙂" t=s.replace("","-") println(t)'), '-字-🙂-\n', ''),
    'lines': (source(r's="a\r\nb\rc" t=s.replace("\r\n","\n") chars=t.replace("\r","\n").chars() println(chars.len()) println(chars[2])'),
              '5\nb\n', ''),
    'alias': (source('s="abc" t=s.replace(s,s) println(t) println(s)'), 'abc\nabc\n', ''),
    'unmatched': (source('s="ab".clone() x=s.replace("x","y") println(x) println(s)'), 'ab\nab\n', ''),
    'return': (source('println(swap("aa")?)', 'fn swap(s:str):str!{out=s.replace("a","b") return ok(out)}'), 'bb\n', ''),
    'propagate': ('fn main():null!{s="a" out=s.replace("a","err") fail out}\n', '', 'err\n'),
    'repeated': (source('s="123" n=4 for i in n {t=s.replace("2","") println(t)}'), '13\n'*4, ''),
}
BAD = {
    'type': source('s="abc" println(s.replace(1,"!"))'),
    'moved': source('s="abc" t=s println(s.replace("b","!")) println(t)'),
    'arity': source('s="x" println(s.replace("x"))'),
    'receiver': source('s=3 println(s.replace("3","x"))'),
}

def check(work, tools, ku, cc):
    stage = tools / 'ku-stage5'
    for name, text in BAD.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(text, encoding='utf-8')
        run(root, ku, 'check', app, reject=True)
        run(root, stage, 'build', app, '-o', root / 'invalid', reject=True)
        if (root / 'invalid').exists():
            raise AssertionError(name)
        print('rejected', name, flush=True)
    for name, (text, output, error) in GOOD.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(text, encoding='utf-8')
        portable = root / 'c'
        print('case', name, flush=True)
        run(root, ku, 'build', app, '--offline', '--release', '-o', root / 'reference')
        run(root, stage, 'build', app, '-o', root / 'independent')
        run(root, stage, 'emit-c', app, '-o', portable)
        run(root, cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
            '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', portable / 'include',
            *sorted(portable.glob('provider-*/unit.c')), '-o', root / 'sanitized')
        app.unlink()
        for target in ('reference', 'independent', 'sanitized'):
            run(work, root / target, output=output, error=error)
        print('matched', name, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku-replace-') as tmp:
        check(Path(tmp).resolve(), args.stage.resolve() / 'bin', args.ku.resolve(), args.cc)
