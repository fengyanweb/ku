"""Boolean edges in the scalar loop lowering, separate from the 156 inputs."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify_for_continue import UNPROVEN
from verify_products import invoke


def control(predicate):
    return ('fn main(){n=0 while(n<6){n+=1 if(' + predicate +
            ') continue if(n==5) break println(n)}}\n')


GOOD = {
    'not': (control('!(n!=3)'), b'1\n2\n4\n'),
    'or': (control('n==3 || 6%(n-3)!=0'), b'1\n2\n4\n'),
    'and': (control('n!=3 && 6%(n-3)==0'), b'3\n'),
    'nested': (control('(n==3 || (n!=4 && 6%(n-3)==0)) && !(n==2)'), b'2\n4\n'),
    'guard': ('fn main(){n=0 while(n<4 && 12%(4-n)==0){n+=1 if(n==3) continue println(n)}}',
              b'1\n2\n4\n'),
    # A mutable left operand is read, never the destination for the join.
    'local': ('fn main(){n=0 flag=true while(n<4){n+=1 if(n==3) continue '
              'live=flag && n<2 println(live) println(flag) flag=!flag}}',
              b'true\ntrue\nfalse\nfalse\nfalse\ntrue\n'),
}

BAD = {
    'not-int': control('!n'),
    'and-left': control('n && n<3'),
    'or-left': control('n || n<3'),
    'and-right': control('false && n'),
    'or-right': control('true || n'),
    'unbound': control('true || missing'),
}


# These are legal in Ku, but this compiler must not invent progress.
# Check them without executing. A conditional write can undo the step.
NO_PROOF = {
    'zero-step': 'fn main(){n=0 while(n<7 && n!=6){n+=0 if(n==3) continue println(n)}}',
    'undo-step': 'fn main(){n=0 while(n<7 && n!=6){n+=1 if(n==3){n=2 continue} println(n)}}',
    'jump-first': 'fn main(){n=0 while(n<7 && n!=6){if(n==3) continue n+=1 println(n)}}',
}


def verify(stage, ku, cc, probe):
    tool = stage / 'bin/ku-stage5'
    products = set()
    for name, (source, expected) in GOOD.items():
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            entry = root / 'main.ku'
            entry.write_text(source, encoding='utf-8')
            if invoke(root, ku, 'run', entry) != expected:
                raise AssertionError((name, 'reference differs'))
            if probe:
                result = subprocess.run([tool, 'check', entry], cwd=root, input=b'',
                                        capture_output=True, timeout=60)
                print(name, 'check', result.returncode, result.stderr[:350], flush=True)
                continue
            invoke(root, tool, 'check', entry)
            invoke(root, tool, 'build', entry, '--cc', cc, '-o', 'program')
            out = root / 'out'
            invoke(root, tool, 'emit-c', entry, '-o', out)
            plan = json.loads((out / 'link-plan.json').read_text(encoding='utf-8'))
            if plan.get('product_types'):
                products.add(name)
            invoke(root, cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
                   '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include',
                   *sorted(out.glob('provider-*/unit.c')), '-o', 'sanitized')
            entry.unlink()
            detached = root / '搬移 目录'
            detached.mkdir()
            for app in ('program', 'sanitized'):
                executable = (root / app).rename(detached / app)
                if invoke(detached, executable) != expected:
                    raise AssertionError((name, app, 'result differs'))
            print('matched', name, 'products' if name in products else 'linked', flush=True)
    if probe:
        return
    if not {'not', 'and', 'or'} <= products:
        raise AssertionError(('scalar loop operations not exercised', products))
    for name, source in {**BAD, **UNPROVEN, **NO_PROOF}.items():
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            entry = root / 'main.ku'
            entry.write_text(source, encoding='utf-8')
            # Never execute a loop lacking an established progress argument.
            invoke(root, ku, 'check', entry, expected=int(name in BAD))
            invoke(root, tool, 'check', entry, expected=1)
            invoke(root, tool, 'build', entry, '-o', 'denied', expected=1)
            if (root / 'denied').exists():
                raise AssertionError((name, 'published rejected program'))
            print('rejected', name, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--probe', action='store_true', help='only compare baseline checks on legal cases')
    args = parser.parse_args()
    verify(args.stage.resolve(), args.ku.resolve(), args.cc, args.probe)
