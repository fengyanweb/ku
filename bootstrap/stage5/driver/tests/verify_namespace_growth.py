"""Exercise field growth in direct local namespace imports, including name isolation."""
from pathlib import Path
import argparse
import tempfile

from verify_object_growth import run


ADD = 'fn Add(x:int):int { return x + 1 }'
KEY = 'fn Key():str { return "new" }'
LOCAL = 'fn Add(Foo:int):int {return Foo+1}'
FOO = 'fn Foo(x:int):int {return x+2}'
DECLS = {
    'generic-t': 'struct T { n:int }',
    'pattern': 'enum E{N(v:int)}',
    'independent-names': 'fn Secret():str {return "x"}',
    'generic-global': 'fn Secret():str {return "x"}',
    'mod-global': 'fn Secret(x:int):int {return x+1}',
    'main-as-local': FOO,
    'both-used': FOO,
    'invalid-inactive': 'fn Foo(x:int):int {return "bad"}',
}
VALID = {
    'generic-t': ('fn Id<T>(x:T):T{return x}', 'o={n:1} o["x"]=lib.Id(o.n) println(o["x"]?)', b'1\n'),
    'inner-local': ('fn Value():int{return 1} fn Read():int{fn Value():int{return 2} return Value()}',
                    'o={} o["a"]=lib.Value() o["b"]=lib.Read() println(o["b"]?)', b'2\n'),
    'main-as-local': (LOCAL, 'o={a:1} o["x"]=lib.Add(2) println(o["x"]?)', b'3\n'),
    'both-used': (LOCAL, 'o={a:1} o["x"]=lib.Add(Foo(2)) println(o["x"]?)', b'5\n'),
    'after-loop': (ADD, 'o={a:1} for lib in [1] { println(lib) } o["x"]=lib.Add(2) println(o["x"]?)', b'1\n3\n'),
    'declared': (ADD, 'o={n:1} o["next"]=lib.Add(o.n) println(o["next"]?.as_int()?)', b'2\n'),
    'empty': (ADD, 'o={} o["next"]=lib.Add(5) println(o["next"]?.as_int()?)', b'6\n'),
    'imported-key': (KEY, 'o={n:1} o[lib.Key()]=2 println(o["new"]?)', b'2\n'),
    'inside-library': ('fn Double(x:int):int! { o={n:x} o["a"]=x*2 return ok(o["a"]?.as_int()?) }',
                       'println(lib.Double(2)?)', b'4\n'),
    'generic': ('fn Id<T>(x:T):T {return x}',
                'o={n:2} o["x"]=lib.Id(o.n) println(o["x"]?.as_int()?)', b'2\n'),
    'nested-clone': (ADD, 'o={p:{n:1}} old=o.clone() o["p"]["next"]=lib.Add(o.p.n) '
                     'println(o.p["next"]?.as_int()?) println(old.p.n)', b'2\n1\n'),
    'effect-order': ('fn Key():str {println("key") return "x"} fn Val():int {println("value") return 4}',
                     'o={n:1} o[lib.Key()]=lib.Val() println(o["x"]?)', b'value\nkey\n4\n'),
}
INVALID = {
    'unused': ('struct Public { n:int }', 'o={} o["a"]=1 println(o["a"]?)'),
    'pattern': (ADD, 'o={} o["a"]=lib.Add(0) e=E.N(2) v=match e{E.N(lib)=>lib.Add(3)} o["b"]=v println(o["b"]?)'),
    'invalid-inactive': (LOCAL, 'o={a:1} o["x"]=lib.Add(2) println(o["x"]?)'),
    'generic-global': ('fn Key<T>(x:T):str{return Secret()}', 'o={n:1} o[lib.Key(1)]=2 println(o["x"]?)'),
    'mod-global': ('fn Add(x:int):int{return Secret(x)}', 'o={a:1} o["x"]=lib.Add(2) println(o["x"]?)'),
    'loop-alias': (ADD, 'o={} o["a"]=lib.Add(0) for lib in [1] {o["x"]=lib.Add(2)} println(o["x"]?)'),
    'destructure-alias': (ADD, 'o={} o["a"]=lib.Add(0) {lib}={lib:1} o["x"]=lib.Add(2) println(o["x"]?)'),
    'shadow': (ADD, 'o={a:1} lib=2 o["x"]=lib.Add(2) println(o["x"]?)'),
    'private': ('fn add(x:int):int {return x+1}', 'o={n:1} o["x"]=lib.add(1) println(o["x"]?)'),
    'not-declared': (KEY, 'o={n:1} o[lib.Key()]=2 println(o.new)'),
    'independent-names': ('fn Key():str {return Secret()}', 'o={n:1} o[lib.Key()]=2 println(o["x"]?)'),
    'immutable': (ADD, 'OBJ={n:1} OBJ["x"]=lib.Add(2) println(OBJ["x"]?)'),
    'moved': (ADD, 'o={n:1} next=o o["x"]=lib.Add(2) println(next.n)'),
    'wrong-argument': (ADD, 'o={n:1} o["x"]=lib.Add("two") println(o["x"]?)'),
    'missing-export': (ADD, 'o={n:1} o["x"]=lib.NoSuchName(1) println(o["x"]?)'),
}


def verify(directory, stage, ku, cc, case):
    driver = stage / 'bin/ku-stage5'
    project = directory / '本地 包'
    project.mkdir()
    lib, body = (VALID.get(case) or INVALID[case])[:2]
    decl = DECLS[case] + '\n' if case in DECLS else ''
    (project / 'library.ku').write_text(lib + '\n', encoding='utf8')
    entry = project / 'main.ku'
    entry.write_text('import lib from "./library.ku"\n' + decl + 'fn main():null! { ' +
                     body + ' return ok(null) }\n', encoding='utf8')
    target = directory / 'compiled'
    if case in INVALID:
        if case == 'immutable':
            run(project, ku, 'run', entry, expected=1, contains=b'immutable variable')
        else:
            run(project, ku, 'check', entry, expected=1)
        run(project, driver, 'check', 'main.ku', expected=1)
        run(project, driver, 'build', 'main.ku', '-o', target, expected=1)
        if target.exists():
            raise AssertionError(case)
        return
    expected = VALID[case][2]
    if run(project, ku, 'run', entry) != expected:
        raise AssertionError(('interpreter', case))
    run(project, driver, 'check', 'main.ku')
    run(project, driver, 'build', 'main.ku', '--cc', cc, '-o', target)
    emitted = directory / 'units'
    run(project, driver, 'emit-c', 'main.ku', '-o', emitted)
    instrumented = directory / 'instrumented'
    run(directory, cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
        '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', emitted / 'include',
        *sorted(emitted.glob('provider-*/unit.c')), '-o', instrumented)
    project.rename(directory / 'unavailable')
    for program in (target, instrumented):
        if run(directory, program) != expected:
            raise AssertionError((program, case))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    for name in (*VALID, *INVALID):
        with tempfile.TemporaryDirectory() as root:
            verify(Path(root).resolve(), args.stage.resolve(), args.ku.resolve(), args.cc, name)
        print('passed', name, flush=True)
