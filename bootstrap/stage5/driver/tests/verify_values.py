#!/usr/bin/env python3
"""Check linked procedures, temporary string views, terminal errors and integer loops."""
from pathlib import Path
import subprocess, os, tempfile, sys


def test(driver, root):
    entry = root / 'demo.ku'

    def build(name, source, ok=True):
        entry.write_text(source, encoding='utf-8')
        result = subprocess.run([driver, 'build', entry, '--cc', os.environ.get('CC','clang'),
                                 '-o', root / name], cwd=root, capture_output=True, timeout=90)
        if (result.returncode == 0) != ok or (root / name).exists() != ok:
            raise ValueError((name, result.returncode, result.stderr[:280]))
        if not ok and (result.returncode not in (1, 2) or not result.stderr or
                       b'error|bootstrap.' not in result.stderr):
            raise ValueError((name, result.stderr[:250]))

    def execute(name, args, output, code=0, error=''):
        proc = subprocess.run([root / name, *args], cwd=root, timeout=12, capture_output=True)
        actual = proc.returncode, proc.stdout, proc.stderr
        if actual != (code, output.encode(), error.encode()):
            raise ValueError((name, args, actual))
        print('passed', name, code)

    build('read', '''import { cli, fs } from "std"
fn greet() { println("Hello") }
fn main(): null! {
    greet()
    here = fs.cwd()?
    println(here)
    args = cli.args()?
    has = args[0].starts_with(" ")
    println(has)
    line = args[0].trim()
    println(line)
    if (args[1].trim() != "") { println("more") }
    return ok(null)
}
''')
    execute('read', ['  甲乙  ', ' '], f'Hello\n{root}\ntrue\n甲乙\n')
    execute('read', ['hello ', ' 1'], f'Hello\n{root}\nfalse\nhello\nmore\n')
    build('trim', '''import { cli } from "std"
fn main(): null! {
    args = cli.args()?
    i = 0
    while (i < args.len()) {
        if (args[i].trim() != "") { println(i) }
        i += 1
    }
    return ok(null)
}
''')
    execute('trim', ['','1 ', '   ', '3', '四'], '1\n3\n4\n')
    build('signed', '''fn negate(n: int): int { return -n }
fn main() { x = 0 - 9223372036854775807 - 1 println(negate(x)) }
''')
    execute('signed', [], '', 1, 'integer overflow\n')
    build('fail', '''fn trouble(): null! { fail "broken" }
fn main(): null! {
    try { trouble()? } catch (problem) { fail problem.message }
    return ok(null)
}
''')
    execute('fail', [], '', 1, 'broken\n')
    build('message', '''fn trouble(): null! { fail "broken" }
fn main(): null! {
    try { trouble()? } catch (problem) { fail "input: " + problem.message }
    return ok(null)
}
''')
    execute('message', [], '', 1, 'input: broken\n')
    for index, source in enumerate([
            'fn help(){return 1} fn main(){help()}',
            'fn help(){println(1)} fn main(){help=1 help()}',
            'fn help(n:int){println(n)} fn main(){help()}',
            'fn main(){println(-true)}',
            'fn main(){n=10 i=0 while(i<n){ i=1 i+=1 }}',
            'fn main(){n=10 i=0 while(i<n){ i+=0 }}',
            'fn main(){n=10 i=0 while(i<n){ n=20 i+=1 }}',
            'fn main(){n=10 i=0 while(i<n){ i+=2 i+=1 }}',
            'fn main():null! { fail 1 + 2 }',
            'import "std.fs"\nfn main():null! {p=fs.cwd("x")? println(p) return ok(null)}',
    ]):
        build(f'invalid{index}', source, False)
    print('rejected 10 invalid or unsupported programs')

    # Unreachable procedures must be checked without linking their providers.
    for n, body in enumerate(('missing()', 'help=2; help()', 'help()?', 'fail "bad"')):
        source = 'fn help(){ println(3) } fn Wrong(){ ' + body + ' } fn main(){ println(1) }'
        build(f'unused{n}', source, False)
    library = root / 'lib.ku'
    library.write_text('fn Value(): int {return 8} fn Mistake(){ missing() }', encoding='utf-8')
    user = 'import { Value } from "./lib"\nfn main(){println(Value())}'
    build('other_module', user, False)
    library.write_text('fn Value(): int {return 8} fn Hidden(){println("unused")}', encoding='utf-8')
    build('separate', user)
    execute('separate', [], '8\n')
    emitted = root / 'reachable'
    subprocess.run([driver, 'emit-c', entry, '-o', emitted], cwd=root, check=True, timeout=90)
    import json
    units = json.loads((emitted / 'link-plan.json').read_bytes())['providers']
    if {u['unit']['export']['source_name'] for u in units} != {'main', 'Value'}:
        raise ValueError('unused function changed the link graph')
    print('unreachable procedure bodies checked, no additional providers')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(prefix='路径 tests ') as directory:
        test(Path(sys.argv[1]).resolve() / 'bin/ku-stage5', Path(directory).resolve())
