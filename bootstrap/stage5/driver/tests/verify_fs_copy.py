#!/usr/bin/env python3
"""Compare linked fs.copy_new with native Ku in a private, relocatable project."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

from verify_fs_temp import command, FS_ERROR


ENTRY = '''import { cli, fs } from "std"
fn Forward(&source: str, &target: str): null! {
    fs.copy_new(source.clone(), target.clone())?
    return ok(null)
}
fn main(): null! {
    args = cli.args()?
    base = args[0].clone()
    root = args[1].clone()
    name = args[2].clone()
    if (args.len() == 3) {
        fs.copy_new(base, root.clone() + name)?
    } else {
        Forward(base, name)?
    }
    println(base)
    return ok(null)
}
'''


def exercise(program, data, cwd):
    def apply(argv, should_copy):
        result = subprocess.run([program, *argv], cwd=cwd, stdin=subprocess.DEVNULL,
                                timeout=12, capture_output=True)
        actual = result.returncode, result.stdout, result.stderr
        expected = (0, (str(argv[0]) + '\n').encode('utf-8'), b'') if should_copy else (1, b'', FS_ERROR)
        if actual != expected or any(data.rglob('.ku-*')):
            raise AssertionError((program.name, argv, actual, expected))
        return actual

    data.mkdir(parents=True)
    source = data / '源 文本'
    destination = data / 'copy 目录'
    destination.mkdir()
    output = destination / '副本'
    results = []
    for payload in (b'', b'\x00\xff\n', b'X' * 1_000_000):
        source.write_bytes(payload)
        args = (source.name, destination.name + '/', output.name)
        results.append(apply(args, True))
        if output.is_symlink() or source.samefile(output) or output.read_bytes() != payload:
            raise ValueError('incorrect copy semantics')
        source.write_bytes(b'changed')
        results.append(apply(args, False))
        if output.read_bytes() != payload:
            raise ValueError('overwrote an existing output')
        output.unlink()
    results.append(apply((source.name, '', output, 'forward'), True))
    if output.read_bytes() != b'changed':
        raise AssertionError('a borrowed path cloned for forwarding lost its data')
    output.unlink()
    failures = [('missing', '', output), (destination, '', output), (source, '', source),
                (source, '', destination), (source, 'absent/', 'new')]
    if os.name == 'posix':
        (data / 'symlink').symlink_to(source.name)
        (data / 'broken').symlink_to('missing')
        failures += [('symlink', '', output), (source, '', 'broken')]
    snapshot = set(data.iterdir())
    for args in failures:
        results.append(apply(args, False))
    if source.read_bytes() != b'changed':
        raise ValueError('damaged source')
    source.write_bytes(b'Z' * 1_000_001)
    results.append(apply((source, '', output), False))
    if set(data.iterdir()) != snapshot or any(destination.iterdir()):
        raise ValueError('failed copy published partial data')
    return results


def negatives(root, stage, ku):
    source = root / 'main.ku'
    launcher = stage / 'bin/ku-stage5'
    bad = [('fn main(): null! { fs.copy_new(' + args + ')? return ok(null) }', reason)
           for args, reason in [('"a"', b'linked_dependency_arity'),
                                ('"a","b","c"', b'linked_dependency_arity'),
                                ('1,"b"', None), ('"a",2', None)]]
    for args in ['p,"b"', '"a",p']:
        bad.append(('fn Bad(&p: str): null! { fs.copy_new(' + args + ')? return ok(null) }\n'
                    'fn main(): null! { Bad("z")? return ok(null) }', b'linked_fs_borrow'))
    bad.append(('fn main(): null! { p="a" other=p fs.copy_new(p,"b")? println(other) return ok(null) }', None))
    for code, reason in bad:
        source.write_text('import "std.fs"\n' + code + '\n', encoding='utf-8')
        command(root, ku, 'check', source, reject=True)
        command(root, launcher, 'check', source, reject=True, reason=reason)
        path = root / 'invalid'
        command(root, launcher, 'build', source, '-o', path, reject=True)
        if path.exists() or path.is_symlink():
            raise AssertionError('published a rejected program')


def verify(root, stage, ku, cc):
    app = root / 'src/main.ku'
    app.parent.mkdir()
    app.write_text(ENTRY, encoding='utf-8')
    launcher = stage / 'bin/ku-stage5'
    out = root / 'portable'
    command(root, launcher, 'emit-c', app, '--root', root, '-o', out)
    plan = json.loads((out / 'link-plan.json').read_bytes())
    fs = [p['unit'] for p in plan['providers'] if p['unit'].get('builtin', [''])[0] == 'std/fs.ku']
    if fs != [{'builtin': ['std/fs.ku', 26], 'symbol': 'KuBootstrapFsCopyNew'}]:
        raise ValueError(('unexpected provider', fs))
    for f in ('fs_mutation.h', 'c_fs_kind.c', 'c_fs_copy.c', 'c_fs_publish.c'):
        if (out / 'include' / f).read_bytes() != (stage / 'bootstrap/stage5/runtime' / f).read_bytes():
            raise ValueError(('incorrect copy implementation', f))
    (root / 'bin').mkdir()
    results = []
    for compiler, flags, label in [(ku, ['--release', '--offline'], 'reference'),
                                   (launcher, ['--root', root, '--cc', cc], 'bootstrap')]:
        target = root / 'bin' / label
        log = command(root, compiler, 'build', app, *flags, '-o', target)
        if compiler == ku and b'native c ok:' not in log:
            raise AssertionError('expected a native reference program')
        relocated = root / ('搬移 ' + label)
        (relocated / 'bin').mkdir(parents=True)
        program = target.rename(relocated / 'bin' / label)
        results.append(exercise(program, relocated / 'src', root))
    if results[0] != results[1]:
        raise AssertionError('copy status or output differs')
    for label, code in [('plain', 'fn main(){ println(42) }'),
                        ('writer', 'import "std.fs"\nfn main():null! { fs.write_new("a", "b")? return ok(null) }')]:
        app.write_text(code + '\n', encoding='utf-8')
        clean = root / label
        command(root, launcher, 'emit-c', app, '--root', root, '-o', clean)
        if (clean / 'include/c_fs_copy.c').exists() or b'KuBootstrapFsCopyNew' in (clean / 'link-plan.json').read_bytes():
            raise AssertionError('unrequested copy provider')
    negatives(root, stage, ku)
    print('PASS copy_new byte compatibility, relocation, no replacement, demand linking and rejection')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku-copy-cli-') as scratch:
        verify(Path(scratch).resolve(), options.stage.resolve(strict=True),
               options.ku.resolve(strict=True), options.cc)
