"""Check enum and scalar template lowering with the original samples and negative cases."""
import argparse
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify_pattern_defaults import source, verify


def cases(fixtures):
    for name, output in [
        ('enum', 'TokenKind.Ident\n'), ('template_string', 'Hello Ku\nscore 100 points\nprice $9.5\n'),
        ('types', 'Ku 0 9.9 true null\n'), ('constants', 'Ku 0.0.8\n'),
        ('builtins', 'len 2\n123!\n'), ('v002_features', 'Hello Ku 30\n'),
    ]:
        yield name, (fixtures / ('examples/' + name + '.ku')).read_bytes(), output.encode()
    enum = 'enum Choice { One Pair(value:int,text:str) }'
    yield 'payload', source('x=Choice.Pair(4,"甲") println(x) println(Choice.One)', enum), 'Choice.Pair(4, 甲)\nChoice.One\n'.encode()
    yield 'render-snapshot', source('n=1 s=`x={n+3}` n=7 println(s) println(`{n}`)'), b'x=4\n7\n'
    yield 'empty', source('println(``) println(`text`)'), b'\ntext\n'
    yield 'unicode', source('s="汉🙂" n=len(s) println(`{s} {n}`)'), '汉🙂 2\n'.encode()
    yield 'escapes', source(r'v=2 println(`\{v\} {v}\t✓`)'), '{v} 2\t✓\n'.encode()
    yield 'capture', source('v=1 f=()=>{return `v={v}`} v=4 println(f())'), b'v=4\n'
    yield 'other-arm-move', b'enum Pick{A B} fn main(){xs=[7] tag=Pick.A v=match tag{Pick.A=>[2] Pick.B=>xs} println(v[0]) println(xs[0])}', None
    yield 'tag-read', b'enum Pick{A B} fn main(){tag=Pick.A v=match tag{Pick.A=>1 Pick.B=>2} println(v) println(tag)}', b'1\nPick.A\n'
    yield 'wrong-enum', b'enum A{Same} enum B{Same} fn main(){x=A.Same y=B.Same println(x==y)}', None
    yield 'short-circuit', b'fn main(){n=3 println(`{false && 8 % (n-3) == 1} {true || 8 % (n-3) == 1}`)}', b'false true\n'
    yield 'unary', b'fn main(){n=3 println(`{-n} {!(n==3)}`)}', b'-3 false\n'
    yield 'copy-read', b'enum E{A(x:int) B} fn main(){t=E.A(4) a=match t{E.A(x)=>x E.B=>1} println(a) println(t)}', b'4\nE.A(4)\n'
    yield 'owned-field', b'enum E{A(x:str) B} fn main(){t=E.A("hi") a=match t{E.A(x)=>x E.B=>"a"} println(a) println(t)}', None
    yield 'payload-wildcard', b'enum E{A(x:str) B} fn main(){t=E.A("hi") a=match t{E.A(_)=>2 E.B=>1} println(a) println(t)}', b'2\nE.A(hi)\n'
    yield 'unknown-variant', source('println(Choice.Five)', enum), None
    yield 'missing-field', source('println(Choice.Pair)', enum), None
    yield 'unknown-name', source('println(`{unknown}`)'), None
    yield 'invalid-add', source('println(`{true + "no"}`)'), None
    yield 'malformed', source('println(`x={}`)'), None
    yield 'missing-end', source('println(`x={a`)'), None
    yield 'reject-statements', source('println(`{1) println(99) (1}`)'), None
    yield 'use-after-move', source('s="done" t=s println("use") println(`{s}`)'), None
    yield 'outside-template', (fixtures / 'examples/error.ku').read_bytes(), None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--fixtures', required=True, type=Path)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    failures = []
    for label, code, answer in cases(args.fixtures):
        with tempfile.TemporaryDirectory() as temp:
            try:
                verify(Path(temp), args.stage.resolve() / 'bin/ku-stage5', args.ku.resolve(),
                       args.cc, label, code, answer)
            except AssertionError as exc:
                print('FAIL', label, exc, flush=True)
                failures.append(label)
            else:
                print('matched' if answer is not None else 'rejected', label, flush=True)
    if failures:
        raise SystemExit('mismatches: ' + ', '.join(failures))


if __name__ == '__main__':
    main()
