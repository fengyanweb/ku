"""Exercise checked cursor loops and jump-edge cleanup in the linked Ku core."""
import argparse
from pathlib import Path
import tempfile

from verify_slice import run, source


GOOD = {
    'split': ('n=6 i=0 lines=["a","b","c","d","e","f"] if(n>1){i=1} '
              'while(i<n){item=lines[i].clone() if(item=="b"){i+=1 continue} println(item) i+=1 println(i)}',
              'c\n3\nd\n4\ne\n5\nf\n6\n'),
    'stable': ('n=6 i=0 if(n>1){i=1} while(i<n){i+=1 println(i)}', '2\n3\n4\n5\n6\n'),
    'skip': ('n=6 i=0 while(i<n){if(i==0){i+=1 continue} println(i) i+=1 println(i)}',
             '1\n2\n2\n3\n3\n4\n4\n5\n5\n6\n'),
    'exit': ('n=7 i=0 while(i<n && i!=6){if(i>0){if(i==2)break} i+=1} println(i)', '2\n'),
    'stride': ('n=7 i=0 while(i<n){if(i==0){i+=1 continue} println(i) i+=2}', '1\n3\n5\n'),
    'nested': ('n=4 i=0 while(i<n){i+=1 if(i>1){for j in i {println(j)}}}', '0\n1\n0\n1\n2\n0\n1\n2\n3\n'),
    'after-break': ('n=5 i=0 s="outside" while(i<n){item=s.clone() i+=1 '
                    'if(i==3){inner=item.clone() println(inner) break} println(item)} println(s)',
                    'outside\n' * 4),
    'two-counts': ('n=3 for i in n { for j in i {println(j)} }', '0\n0\n1\n'),
    'empty': ('n=0 i=0 while(i<n){i+=1 println(i)} println(i)', '0\n'),
}

# Some loops are legal in full Ku, but progress cannot be proved in the
# independent compiler. Inspect the emitted plan only. Never execute them.
UNPROVEN = {
    'partial': 'if(i>0){i+=1} println(i)',
    'zero': 'i+=0 println(i)',
    'reset': 'i+=1 if(i>0){i=0} println(i)',
    'early': 'if(i==0)continue i+=1 println(i)',
    'rhs': 'n+=1 i+=1 println(i)',
    'sibling': 'if(i>0){i+=1}else{continue} i+=1 println(i)',
}


def check(work, tools, ku, cc):
    for name, body in UNPROVEN.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(source('n=7 i=0 while(i<n){' + body + '}'), encoding='utf-8')
        (root / 'modules.txt').write_text('main.ku\n', encoding='utf-8')
        run(root, ku, 'check', app)
        run(root, tools / 'ku-bootstrap', 'emit-unit-plan', 'modules.txt', 'main', reject=True)
        run(root, tools / 'ku-stage5', 'check', app, reject=True)
        print('unproven', name, flush=True)
    for name, (body, output) in GOOD.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(source(body), encoding='utf-8')
        run(root, ku, 'build', app, '--offline', '--release', '-o', root / 'reference')
        stage = tools / 'ku-stage5'
        run(root, stage, 'build', app, '-o', root / 'independent')
        portable = root / 'c'
        run(root, stage, 'emit-c', app, '-o', portable)
        run(root, cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
            '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', portable / 'include',
            *sorted(portable.glob('provider-*/unit.c')), '-o', root / 'sanitized')
        app.unlink()
        for target in ('reference', 'independent', 'sanitized'):
            run(work, root / target, output=output)
        print('matched', name, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku-cursor-') as tmp:
        check(Path(tmp).resolve(), args.stage.resolve() / 'bin', args.ku.resolve(), args.cc)
