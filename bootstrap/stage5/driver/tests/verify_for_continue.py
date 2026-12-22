"""Check integer-count for jumps, lexical cleanup and loop-scope isolation."""
import argparse
from pathlib import Path
import tempfile

from verify_slice import run, source


GOOD = {
    'sum': (source('n=4 t=0 for i in n {t+=i} println(t)'), '6\n', ''),
    'alias': (source('v=3 v+=v println(v)'), '6\n', ''),
    'overflow': (source('v=9223372036854775807 step=1 v+=step println(v)'), '', 'integer overflow\n'),
    'conditional': (source('t=0 n=4 i=0 while(i<n){t+=i i+=1} println(t)'), '6\n', ''),
    'skip-first': (source('n=4 for i in n { if(i==0) continue println(i) }'),
                   '1\n2\n3\n', ''),
    'skip-every': (source('n=3 for i in n { println(i) continue } println(n)'),
                   '0\n1\n2\n3\n', ''),
    'skip-last': (source('n=3 total=0 for i in n { if(i==2){continue} total+=i } println(total)'),
                  '1\n', ''),
    'empty': (source('n=0 for i in n { println(i) continue } println(n)'),
              '0\n', ''),
    'negative-count': (source('n=0-1 for i in n { println(i) continue } println(n)'),
                       '', 'for int iterator expects a non-negative int\n'),
    'guard': (source('n=6 for i in n { if(i>0){ if(i<4){continue} } println(i) }'),
              '0\n4\n5\n', ''),
    'break-after-skip': (source('n=7 for i in n { if(i==1){continue} if(i==4){break} '
                                'println(i) } println("done")'),
                         '0\n2\n3\ndone\n', ''),
    'snapshot': (source('n=4 for i in n { n=0 if(i==1){continue} println(i) } println(n)'),
                 '0\n2\n3\n0\n', ''),
    'owned': (source('s="字幕".clone() n=5 for i in n { item=s.clone() '
                     'if(i==1){ nested=item.clone() println(nested) continue } '
                     'if(i==3){break} println(item) } println(s)'),
              '字幕\n' * 4, ''),
    'nested': (source('n=3 for i in n { if(i==1){continue} '
                      'for j in n { if(j==0){continue} if(j==2){break} println(i*10+j) } '
                      'println(i) } println(n)'),
               '1\n0\n21\n2\n3\n', ''),
    'outer-live': (source('s="keep".clone() n=2 for i in n { outer=s.clone() '
                          'for j in n { inner=outer.clone() if(j==i){continue} println(inner) } '
                          'println(outer) } println(s)'),
                   'keep\n' * 5, ''),
}

# Both front ends must reject these programs. No generated artifact is run.
BAD = {
    'mismatch': source('t=0 s="1" t+=s'),
    'const': source('T=1 s=2 T+=s'),
    'invalid-add': source('x=true y=false x+=y'),
    'outside': source('continue'),
    'after-loop': source('n=2 for i in n { println(i) } continue'),
    'not-count': source('n=true for i in n { if(i==0){continue} }'),
    'bad-guard': source('n=2 for i in n { if(i){continue} }'),
    'local-escaped': source('n=2 for i in n { local="x".clone() if(i==0){continue} '
                            'println(local) } println(local)'),
    'moved-on-continue': source('s="keep".clone() n=2 for i in n { if(i==0){ '
                                'taken=s println(taken) continue } println(s) } println(s)'),
}

# The inner while must prove its own progress. An outer C for increment cannot
# justify a continue targeting the inner loop. Check only, never execute.
UNPROVEN = {
    'bound-increment': source('n=4 i=0 step=1 while(i<n){n+=step i+=1}'),
    'cursor-decrement': source('n=4 i=0 step=0-1 while(i<n){i+=step i+=1}'),
    'advance-bound': source('n=4 i=0 step=1 while(i<n){n+=step i+=1 println(i)}'),
    'pair-bound': source('x=3 y=2 a=0 b=0 step=1 while(a<x || b<y){'
                         'x+=step if(b>=y || (a<x && a<=b)){a=a+1}else{b=b+1}}'),
    'no-inner-step': source('n=2 for i in n { j=0 while(j<n){ if(j==0){continue} '
                            'j+=1 } println(i) }'),
}


def check(work, tools, ku, cc):
    stage = tools / 'ku-stage5'
    for name, text in {**BAD, **UNPROVEN}.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(text, encoding='utf-8')
        run(root, ku, 'check', app, reject=name in BAD)
        if name in UNPROVEN:
            (root / 'modules.txt').write_text('main.ku\n', encoding='utf-8')
            run(root, tools / 'ku-bootstrap', 'emit-unit-plan', 'modules.txt', 'main', reject=True)
            run(root, stage, 'check', app, reject=True)
        else:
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
    with tempfile.TemporaryDirectory(prefix='ku-for-continue-') as tmp:
        check(Path(tmp).resolve(), args.stage.resolve() / 'bin', args.ku.resolve(), args.cc)
