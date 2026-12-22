"""Exercise braced if bodies followed by a single else statement, through the real project reader."""
from argparse import ArgumentParser
import json
from pathlib import Path
import subprocess as sp
from tempfile import TemporaryDirectory


VALID = {
    'return': ('fn Pick(n:int):int { if (n>0) {return n} else return 4 } '
               'fn main(){println(Pick(3)) println(Pick(0))}', b'3\n4\n'),
    'sibling': ('fn main(){if (false) { println(1) } else println(2); println(3)}', b'2\n3\n'),
    'nested': ('fn Pick(n:int):int {if(n>0){return 1} else if(n<0){return 2} else return 3} '
               'fn main(){println(Pick(0)) println(Pick(1)) println(Pick(-1))}', b'3\n1\n2\n'),
    'fail': ('fn main():null!{if(true){println(9)}else fail "not taken" return ok(null)}', b'9\n'),
    'branch': ('fn main(){if(true){println(7)}else println(6)\nprintln(8)}', b'7\n8\n'),
    'braces': ('fn main(){if(false){println(5)}else{println(0)} println(1)}', b'0\n1\n'),
}
INVALID = {
    'absent': 'fn main(){if(true){} else }',
    'repeated': 'fn main(){if(true){} else else println(1)}',
    'trailing': 'fn main(){if(true){} else println(1) else println(2)}',
    'eof': 'fn main(){if(true){} else',
    'orphan': 'fn main(){else println(1)}',
}


def run(root, *argv, invalid=False):
    r = sp.run(argv, cwd=root, stdin=sp.DEVNULL, capture_output=True, timeout=60)
    if r.returncode != int(invalid) or invalid and not r.stderr:
        raise RuntimeError((argv, r.returncode, r.stderr[:350]))
    return r.stdout


def verify_reader(directory):
    # The core and the installed IR reader each compile their own stage-3
    # parser. A successful check-project cannot certify the second copy.
    source = VALID['sibling'][0] + '\n'
    with TemporaryDirectory() as td:
        root = Path(td).resolve()
        (root / 'module.ku').write_text(source, encoding='utf8')
        (root / 'modules.txt').write_text('module.ku\n', encoding='ascii')
        run(root, directory / 'ku-bootstrap', 'check-project', 'modules.txt')
        for mode in ('linked', 'declared'):
            (root / 'mode').write_text(mode, encoding='ascii')
            data = run(root, directory / 'ku-flow')
            rows = [json.loads(line) for line in data.splitlines()]
            branch, = [row for row in rows if row['op'] == 'branch']
            yes, no = branch['regions']
            prints = [row for row in rows if row['op'] == 'discard']
            if (len(prints) != 3 or yes != [prints[0]['id']] or no != [prints[1]['id']]
                    or branch['span'][1] > prints[2]['span'][0]):
                raise ValueError('incorrect single-else region in ' + mode)


def verify(stage, ku):
    for name in [*VALID, *INVALID]:
        bad = name in INVALID
        source, expected = (INVALID[name], b'') if bad else VALID[name]
        with TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            (root / 'main.ku').write_text(source + '\n', encoding='utf8')
            (root / 'modules.txt').write_text('main.ku\n', encoding='ascii')
            run(root, ku, 'check', 'main.ku', invalid=bad)
            run(root, stage / 'bin/ku-bootstrap', 'check-project', 'modules.txt', invalid=bad)
            run(root, stage / 'bin/ku-stage5', 'build', 'main.ku', '-o', 'app', invalid=bad)
            if bad:
                if (root / 'app').exists():
                    raise RuntimeError('invalid program linked: ' + name)
            else:
                oracle = run(root, ku, 'run', 'main.ku')
                (root / 'main.ku').unlink()
                actual = run(root, root / 'app')
                if oracle != expected or actual != expected:
                    raise RuntimeError((name, expected, oracle, actual))
        print('verified', name, flush=True)


if __name__ == '__main__':
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    args = parser.parse_args()
    verify_reader(args.stage.resolve() / 'bin')
    verify(args.stage.resolve(), args.ku.resolve())
