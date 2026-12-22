"""Check method, namespace and tail Result calls through the linked compiler."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile


def source(code, helpers=''):
    return helpers + '\nfn main(): null! { ' + code + ' return ok(null) }\n'


GOOD = {
    'suffix': (source('name="字幕.SrT" target=name.slice(0,name.len()-4)? println(target) println(name)'),
               '字幕\n字幕.SrT\n', ''),
    'tail': (source('println(first("👋x")?)', 'fn first(&path:str):str!{return path.clone().slice(0,1)}'),
             '👋\n', ''),
    'unicode': (source('println("a👋b".slice(1,2)?)'), '👋\n', ''),
    'empty': (source('s="ab" println(s.slice(2,2)?) println(s)'), '\nab\n', ''),
    'owned-index': (source('xs=["AB","CD"] s=xs[0].slice(0,1)? println(s) println(xs[0])'), 'A\nAB\n', ''),
    'implicit': (source('println(string.slice("test",0,1)?)'), 't\n', ''),
    'caught': (source('s="input" try { x=s.clone().slice(0,9)? println(x) } '
                      'catch(e) { println(e.message) } println(s)'),
               'string.slice end 9 out of bounds for length 5\ninput\n', ''),
    'message': ('fn main():null!{s="bad".slice(0,3)? fail s}\n', '', 'bad\n'),
    'explicit': (source('name="keep" s=string.slice(name,0,2)? println(s) println(name)',
                        'import "std.string"'), 'ke\nkeep\n', ''),
    'bounds': (source('println("abc".slice(2,1)?)'), '', 'string.slice start must be <= end\n'),
    'negative': (source('println("abc".slice(-1,1)?)'), '', 'string.slice indexes must be >= 0\n'),
    'past': (source('println("字🙂".slice(1,3)?)'), '', 'string.slice end 3 out of bounds for length 2\n'),
}
BAD = {
    'loan': source('println(first("file")?)', 'fn first(&p:str):str!{return p.slice(0,1)}'),
    'borrowed-index': source('s=["a"] println(first(s)?)', 'fn first(&s:[str]):str!{return s[0].slice(0,1)}'),
    'kind': source('x=18 println(x.slice(0,1)?)'),
    'bound-type': source('x="ok" println(x.slice(true,1)?)'),
    'arity': source('x="ok" println(x.slice(1)?)'),
    'moved': source('x="abc" t=x println(x.slice(0,1)?) println(t)'),
    'wrong-namespace': source('println(fs.slice("test",0,1)?)', 'import "std.fs"'),
    'implicit-borrow': source('println(first("file")?)',
                              'fn first(&s:str):str!{return string.slice(s,0,1)}'),
    'mixed-literal': source('xs=["A",1] println(xs[0])'),
    'missing-method-receiver': source('println(other.slice(0,1)?)'),
    'wrong-error': 'fn main():null!{n=3 fail n}\n',
}


def run(cwd, *cmd, error='', output=None, reject=False):
    p = subprocess.run(cmd, cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True, timeout=65)
    if reject:
        if p.returncode != 1 or not p.stderr:
            raise AssertionError((cmd, p.returncode, p.stdout[:240], p.stderr[:240]))
    elif (p.returncode, p.stderr) != (int(bool(error)), error.encode()) or (
            output is not None and p.stdout != output.encode()):
        raise AssertionError((cmd, p.returncode, p.stdout[:240], p.stderr[:480]))


def check(work, stage, ku, cc):
    for name, (text, output, err) in GOOD.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(text, encoding='utf-8')
        portable = root / 'c'
        run(root, ku, 'build', app, '--offline', '--release', '-o', root / 'reference')
        run(root, stage, 'build', app, '-o', root / 'independent')
        run(root, stage, 'emit-c', app, '-o', portable)
        plan = json.loads((portable / 'link-plan.json').read_bytes())
        providers = [u['unit'] for u in plan['providers'] if u['unit'].get('builtin') == ['std/string.ku', 2]]
        if len(providers) != 1 or providers[0]['symbol'] != 'KuBootstrapStringSlice':
            raise AssertionError((name, providers))
        run(root, cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
            '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', portable / 'include',
            *sorted(portable.glob('provider-*/unit.c')), '-o', root / 'sanitized')
        app.unlink()
        for target in ('reference', 'independent', 'sanitized'):
            run(work, root / target, output=output, error=err)
        print('matched', name, flush=True)
    for name, text in BAD.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(text, encoding='utf-8')
        for tool in (ku, stage):
            run(root, tool, 'check', app, reject=True)
        run(root, stage, 'build', app, '-o', root / 'invalid', reject=True)
        if (root / 'invalid').exists():
            raise AssertionError(name)
        print('rejected', name, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku-slice-') as tmp:
        check(Path(tmp).resolve(), args.stage.resolve() / 'bin/ku-stage5', args.ku.resolve(), args.cc)
