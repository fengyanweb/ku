"""Compare result tags, immutable operand views, and negative programs."""
import argparse
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify_pattern_defaults import source, verify


def cases():
    # The original opt_ok program stays in the independent language suite.
    # Check both tags and both type orders, with the owner still nullable.
    rec = 'struct R{n:int} '
    def task(body, decl=rec):
        return (decl + 'async fn main():null! {' + body + ' return ok(null)}').encode()
    yield 'opt-present', task('a:R|null=R{n:11} println(a?.n)'), b'11\n'
    yield 'opt-null', task('a:R|null=null println(a?.n)'), b'null\n'
    yield 'opt-reversed', task('a:null|R=R{n:0} println(a?.n)'), b'0\n'
    yield 'opt-missing', task('a:R|null=R{n:5} println(a?.absent)'), b'null\n'
    yield 'opt-ordinary', task('a=R{n:1} println(a?.n)'), b'1\n'
    yield 'opt-null-only', task('a=null println(a?.n)'), b'null\n'
    yield 'opt-null-member', task('a:R|null=R{n:null} println(a?.n)', 'struct R{n:int|null} '), b'null\n'
    yield 'opt-array-hit', task('arr=[R{n:5}] x=arr.first() println(x?.n)'), b'5\n'
    yield 'opt-array-miss', task('arr:[R]=[] x=arr.first() println(x?.n)'), b'null\n'
    yield 'opt-unguarded', task('a:R|null=R{n:5} println(a?.n) println(a.n)'), None
    yield 'opt-after-move', task('a:R|null=R{n:5} b=a println(a?.n)'), None
    yield 'opt-scalar', task('a:int|null=1 println(a?.n)'), None
    yield 'array-ends', source('a=[2,0] println(a.first()) println(a.last()) println(a.len())'), b'2\n0\n2\n'
    yield 'array-false', source('a=[true,false] println(a.last()) println([0].first())'), b'false\n0\n'
    yield 'array-empty', source('a:[str]=[] println(a.first()) println(a.last()) println([""].first())'), b'null\nnull\n\n'
    yield 'array-view', source('a=["Ku"+"!",""] b=["中文🙂"] c=a.concat(b) '
                               'println(a.len()) println(b.len()) println(c.first()) println(c.last())'), '2\n1\nKu!\n中文🙂\n'.encode()
    yield 'array-return', source('println(head(["return"])) println(head([]))',
                                 'fn head(a:[str]):str|null{return a.first()}'), b'return\nnull\n'
    yield 'array-chain', source('a=[2,3] b=a.concat(a) println(b.len()) println(b.concat([4]).last()) println(a.len())'), b'4\n4\n2\n'
    yield 'array-nested', source('a=[[1],[2,3]] b=a.concat([[4]]) println(b.len()) println(a.len())'), b'3\n2\n'
    yield 'array-optional', source('a:[int|null]=[null] b=[2] c=a.concat(b) println(c.first()) println(c.last())'), b'null\n2\n'
    yield 'array-narrow', source('a=[[1]] x=a.first() if (x!=null) {println(x.len())}'), b'1\n'
    yield 'array-null-index', source('a=[[3]] v=a.last() println(v[0])'), None
    yield 'array-null-field', source('a=[R{n:2}] v=a.first() println(v.n)', 'struct R {n:int}'), None
    # Global len accepts Any and checks the actual payload. A nullable
    # array still cannot call the array-specific len method without a guard.
    yield 'array-null-len', source('x=[[1]].first() println(len(x))'), b'1\n'
    yield 'array-null-for', source('x=[[1]].last() for n in x {println(n)}'), None
    yield 'array-second-invalid', source('a=[1] println(a.first()) b=1 println(b.last())'), None
    yield 'array-hidden', source('first=1 a=[1] println(first()) println(a.first())','fn first():int{return 7}'), None
    yield 'array-nullable-full', source('a=[[1]] x=a.first() println(x.len())'), None
    yield 'array-nullable-empty', source('a:[[int]]=[] x=a.last() println(x.is_empty())'), None
    yield 'array-guard-shadow', source('a=[0] println(a.first()) f=1 println(f())', 'fn f():int{return 1}'), None
    yield 'array-fake-receiver', source('x=7 a=[1] println(x.first()) println(a.first())'), None
    yield 'array-fault-count', source('a=[1] println(a.first(0))'), None
    yield 'array-fault-receiver', source('a=[1] b=["1"] println(a.concat(b))'), None
    yield 'array-fault-view', source('a=["x"] println(head(a))',
                                     'fn head(&a:[str]):str|null{return a.first()}'), None
    yield 'array-fault-move', source('a=["x"] b=a println(a.last()) println(b.len())'), None


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    failures = []
    for name, code, answer in cases():
        with tempfile.TemporaryDirectory() as folder:
            try:
                verify(Path(folder), args.stage.resolve() / 'bin/ku-stage5',
                       args.ku.resolve(), args.cc, name, code, answer)
            except AssertionError as exc:
                print('FAIL', name, exc, flush=True)
                failures.append(name)
            else:
                print('matched' if answer is not None else 'rejected', name, flush=True)
    if failures:
        raise SystemExit(', '.join(failures))
