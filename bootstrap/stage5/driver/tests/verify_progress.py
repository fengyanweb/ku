"""Check increasing strides, clipped ranges and two-cursor loop progress."""
import argparse
from pathlib import Path
import tempfile

from verify_slice import run, source


def paired(test='b>=y || (a<x && a<=b)', first='a=a+1', second='b=b+1',
           before='', after='', setup='x=3 y=2 a=0 b=0'):
    return (setup + ' while(a<x || b<y){ ' + before + ' if(' + test + '){ '
            + first + ' }else{ ' + second + ' } ' + after + ' }')


def clipped(cap='t=n', before_step='', stride='width'):
    return ('n=5 width=1 while(width<n){ i=0 while(i<n){ t=i+' + stride
            + ' if(t>n){ ' + cap + ' } ' + before_step + ' i=t } width=width*2 }')


# Visit two adjacent half-open runs. A final, incomplete pair forces both
# possible single-live states. The order distinguishes the tie breaker.
MIXED = '''
n=5
width=1
while(width<n) {
    println(width)
    start=0
    while(start<n) {
        mid=start+width
        if(mid>n){mid=n}
        end=mid+width
        if(end>n){end=n}
        left=start
        right=mid
        while(left<mid || right<end) {
            if(right>=end || (left<mid && left+width<=right)) {
                println(left)
                left=left+1
            } else {
                println(right)
                right=right+1
            }
        }
        start=end
    }
    width=width*2
}
'''

GOOD = {
    'growth': ('n=15 i=2 while(i<n){println(i) i=i*3} println(i)', '2\n6\n18\n', ''),
    'no-iterations': ('n=1 i=1 while(i<n){println(i) i=i*2} println(i)', '1\n', ''),
    'clipped': (clipped(before_step='println(t)'), '1\n2\n3\n4\n5\n2\n4\n5\n4\n5\n', ''),
    'pair': (paired(first='println(a) a=a+1', second='println(b+10) b=b+1'),
             '0\n10\n1\n11\n2\n', ''),
    'left-empty': (paired(setup='x=0 y=2 a=0 b=0') + ' println(a) println(b)', '0\n2\n', ''),
    'right-empty': (paired(setup='x=4 y=0 a=0 b=0') + ' println(a) println(b)', '4\n0\n', ''),
    'mixed': (MIXED, '1\n0\n1\n2\n3\n4\n2\n0\n2\n1\n3\n4\n4\n0\n4\n1\n2\n3\n', ''),
    'overflow': ('n=9223372036854775807 i=4611686018427387904 while(i<n){i=i*2} println(i)',
                 '', 'integer overflow\n'),
}

# Type-correct in full Ku. Some of these loops never terminate. Neither the
# reference executable nor an independent executable may be run in this set.
UNPROVEN = {
    'captured-index': ('n=5 w=1 sink:[int]=[] fn reset():null!{sink=sink.push(w) w=0 return ok(null)} '
                       'w=1 reset()? while(w<n){w=w*2}'),
    'zero-start': 'n=7 i=0 while(i<n){i=i*2}',
    'unit-factor': 'n=7 i=1 while(i<n){i=i*1}',
    'other-base': 'n=7 i=1 while(i<n){i=n*2}',
    'reset-growth': 'n=7 i=1 while(i<n){if(i>0){i=0} i=i*2}',
    'moving-bound': 'n=7 i=1 while(i<n){if(i>0){n=n+1} i=i*2}',
    'zero-stride': 'n=5 width=0 i=0 while(i<n){t=i+width if(t>n){t=n} i=t}',
    'wrong-cap': clipped(cap='t=i'),
    'reset-clipped': clipped(before_step='if(t>0){t=i}'),
    'unproved-stride': clipped(stride='i'),
    'no-first-live-check': paired(test='b>=y || a<=b'),
    'wrong-empty-bound': paired(test='b>=x || (a<x && a<=b)'),
    'wrong-cursor': paired(first='b=b+1'),
    'zero-advance': paired(second='b=b+0'),
    'jump-before-advance': paired(before='if(a==0){continue}'),
    'reset-pair': paired(after='if(a>0){a=0}'),
    'write-inside-arm': paired(first='if(b==0){x=x+1} a=a+1'),
}


def check(work, tools, ku, cc):
    stage = tools / 'ku-stage5'
    for name, body in UNPROVEN.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(source(body), encoding='utf-8')
        (root / 'modules.txt').write_text('main.ku\n', encoding='utf-8')
        run(root, ku, 'check', app)
        run(root, tools / 'ku-bootstrap', 'emit-unit-plan', 'modules.txt', 'main', reject=True)
        run(root, stage, 'check', app, reject=True)
        print('unproven', name, flush=True)
    for name, (body, output, error) in GOOD.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(source(body), encoding='utf-8')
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
    with tempfile.TemporaryDirectory(prefix='ku-progress-') as tmp:
        check(Path(tmp).resolve(), args.stage.resolve() / 'bin', args.ku.resolve(), args.cc)
