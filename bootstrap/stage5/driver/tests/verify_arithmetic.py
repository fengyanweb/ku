"""Compare checked scalar updates and owned fields through both compilers."""
import argparse
from pathlib import Path
import tempfile

from verify_slice import run, source


def record(body):
    return source(body, 'struct Span { start:int end:int text:str }')


INIT = 'f=Span{start:13,end:19,text:"keep"} '
CASES = {
    'subtract': (source('start=6100 cut=600 start-=cut println(start)'), '5500\n', ''),
    'mixed': (source('x=123 x-=9 x*=3 x/=2 x%=7 println(x)'), '3\n', ''),
    'self': (source('x=11 x-=x println(x)'), '0\n', ''),
    'nested': (source('x=59 n=2 for j in n {if(j==1){x-=j}} println(x)'), '58\n', ''),
    'rebind': (source('x=23 y=7 x*=y x/=y x%=y println(x)'), '2\n', ''),
    'members': (record(INIT + 'd=7 f.start+=d f.end+=d println(f.start) println(f.end)'), '20\n26\n', ''),
    'alias': (record(INIT + 'f.start+=f.start println(f.start)'), '26\n', ''),
    'text': (record(INIT + 'f.start+=-5 f.text+="!" println(f.start) println(f.text)'), '8\nkeep!\n', ''),
    'overflow': (record('f=Span{start:9223372036854775807,end:0,text:"x"} f.start+=1 println(f.start)'),
                 '', 'integer overflow\n'),
    'zero': (source('x=47 y=0 x/=y println(x)'), '', 'division by zero\n'),
    'underflow': (source('x=0-9223372036854775807 x-=2 println(x)'), '', 'integer overflow\n'),
}
REJECT = {
    'borrowed': source('f=Span{start:13} change(f)?',
                       'struct Span { start:int }\nfn change(&f:Span):null!{f.start+=7 return ok(null)}'),
    'nonint': record(INIT + 'f.start+="x"'),
    'flag': source('okFlag=true okFlag-=1'),
    'missing': source('x-=1'),
    'moved': record(INIT + 'g=f f.start+=1 println(g.start)'),
    'read-only': source('println(update(1))', 'fn update(x:int):int{x-=2 return x}'),
    'moved-string': record(INIT + 's=f.text f.text+="x" println(s)'),
}


def check(work, stage, ku, cc):
    for name, text in REJECT.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(text, encoding='utf-8')
        for tool in (ku, stage):
            run(root, tool, 'check', app, reject=True)
        run(root, stage, 'build', app, '-o', root / 'invalid', reject=True)
        if (root / 'invalid').exists():
            raise AssertionError(name)
        print('rejected', name, flush=True)
    for name, (text, output, error) in CASES.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(text, encoding='utf-8')
        portable = root / 'c'
        print('case', name, flush=True)
        run(root, ku, 'build', app, '--release', '--offline', '-o', root / 'reference')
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
    with tempfile.TemporaryDirectory(prefix='ku-arith-') as tmp:
        check(Path(tmp).resolve(), args.stage.resolve() / 'bin/ku-stage5', args.ku.resolve(), args.cc)
