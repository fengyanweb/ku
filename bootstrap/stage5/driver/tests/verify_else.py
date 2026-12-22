"""Exercise braced branches ending in a single inline else-if and a following sibling."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile


def invoke(argv, work, *, reject=False):
    result = subprocess.run(argv, cwd=work, capture_output=True, timeout=45,
                            stdin=subprocess.DEVNULL)
    if reject:
        if result.returncode != 1 or b'error|bootstrap.parser' not in result.stderr:
            raise ValueError(f'expected a syntax diagnostic, got {result}')
    elif result.returncode or result.stderr:
        raise ValueError(f'{argv}: {result.returncode} {result.stderr[:250]!r}')
    return result.stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('compiler', type=Path, help='ku-bootstrap or ku-bootstrap-stage1')
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--ku', type=Path, required=True)
    args = parser.parse_args()
    cases = [
        ('if(x==1){println(1)}else if(x==2) println(2); println(3)', b'2\n3\n'),
        ('if(x==2){println(4)}else if(x==3) println(3) println(5)', b'4\n5\n'),
        ('if(x==1){}else if(x==2){println(7)}else if(x==3) println(1) else println(6) println(9)', b'7\n9\n'),
        ('if(x==1){}else if(x==3){}else if(x==2) println(4); println(8)', b'4\n8\n'),
        ('if(true){if(false){}else if(true) println(3) println(4)}else{println(8)}', b'3\n4\n'),
        ('if(x==2){if(true){println(2)}else if(true) println(9)} println(4)', b'2\n4\n'),
        ('if(x==1){println(1)}else if(x==2) println(2)', b'2\n'),
    ]
    compiler = args.compiler.resolve(strict=True)
    for body, answer in cases:
        with tempfile.TemporaryDirectory() as work:
            root = Path(work).resolve()
            source = root / 'main.ku'
            source.write_text('fn main(){x=2 ' + body + '}\n')
            (root / 'modules.txt').write_text('main.ku\n')
            if invoke([args.ku, 'run', 'main.ku'], root) != answer:
                raise ValueError(f'Stage 0 control-flow mismatch: {body}')
            plan = json.loads(invoke([compiler, 'emit-unit-plan', 'modules.txt', 'main'], root))
            symbol = plan['export']['symbol']
            if not symbol.isidentifier() or not symbol.isascii():
                raise ValueError('invalid exported C symbol')
            code = invoke([compiler, 'emit-unit', 'modules.txt', 'main'], root)
            (root / 'entry.c').write_bytes(code + f'\nint main(void){{return {symbol}();}}\n'.encode())
            invoke([args.cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra',
                    '-Werror', 'entry.c', '-o', 'app'], root)
            source.unlink()
            if invoke([root / 'app'], root) != answer:
                raise ValueError(f'misattached statement: {body}')
    # Linked loop lowering separately requires a stable bound. The parser
    # still must accept the inline arm, increment and both closing braces.
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        (root / 'main.ku').write_text('fn main(){x=2 while(x<4){if(x==2){println(2)}else if(x==3) println(3) x=x+1} println(x)}')
        (root / 'modules.txt').write_text('main.ku\n')
        invoke([compiler, 'check-project', 'modules.txt'], root)
    for invalid in ('if(true){}else if(false)', 'if(true){}else if(true) println(1) else',
                    'if(true){}else if(true) println(1) else println(2) else println(3)'):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            (root / 'main.ku').write_text('fn main(){' + invalid + '}')
            (root / 'modules.txt').write_text('main.ku\n')
            invoke([compiler, 'check-project', 'modules.txt'], root, reject=True)
    print(f'{len(cases)} detached C11 programs and 3 malformed branches checked')


if __name__ == '__main__':
    main()
