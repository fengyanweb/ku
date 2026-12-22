#!/usr/bin/env python3
"""Check fs.exists as a distinct, demand-linked predicate on relocated and emitted programs."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import tempfile


ENTRY = '''import { cli, fs } from "std"
fn present(&path: str): bool {
    return fs.exists(path.clone())
}
fn main(): null! {
    args = cli.args()?
    i = 0
    while (i < args.len()) {
        path = args[i].clone()
        exists = fs.exists(path)
        println(exists)
        println(present(path))
        if (path != "") {
            if (!fs.exists(path.clone() + "/ku.mod")) {
                println("absent")
            } else {
                println("manifest")
            }
        }
        i += 1
    }
    return ok(null)
}
'''


def command(root, *args, negative=False):
    p = subprocess.run(args, cwd=root, stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
    if negative:
        if p.returncode not in (1, 2) or not p.stderr:
            raise ValueError(('expected rejection', args[:2], p.returncode, p.stderr[:256]))
    elif p.returncode or p.stderr:
        raise ValueError((args[:2], p.returncode, p.stderr[:480]))
    return p.stdout


def cases(root, cwd, products):
    root.mkdir(parents=True)
    regular = '字幕 A.txt'
    folder = '项目 目录'
    (root / regular).write_bytes(b'unchanged')
    (root / folder).mkdir()
    manifest = root / folder / 'ku.mod'
    manifest.write_bytes(b'private fixture\n')
    paths = [
        (regular, True, False), (folder, True, True), (folder + '/.', True, True),
        ('not found', False, False), ('', True, None), (str(root / regular), True, False),
        (str(root / folder), True, True),
    ]
    if os.name == 'posix':
        (root / 'link').symlink_to(regular)
        (root / 'folder-link').symlink_to(folder, target_is_directory=True)
        (root / 'dangling').symlink_to('missing')
        os.mkfifo(root / 'pipe')
        paths.extend([('link', True, False), ('folder-link', True, True), ('dangling', False, False),
                      ('pipe', True, False), ('x' * 32769, False, False)])
    expected = []
    for _, found, package in paths:
        expected.extend(['true' if found else 'false'] * 2)
        if package is not None:
            expected.append('manifest' if package else 'absent')
    output = ('\n'.join(expected) + '\n').encode()
    for product in products:
        actual = command(cwd, product, *(path for path, _, _ in paths))
        if actual != output:
            raise ValueError((product.name, actual, output))
    if (root / regular).read_bytes() != b'unchanged' or manifest.read_bytes() != b'private fixture\n':
        raise ValueError('query changed original files')


def rejections():
    fs = 'import "std.fs"\n'
    for bad in ('fs.exists()', 'fs.exists("x", "y")', 'fs.exists(17)', 'fs.exists(false)', 'fs.exists("x")?'):
        yield fs + 'fn main():null! { result = ' + bad + ' println(result) return ok(null) }'
    yield fs + 'fn Bad(&p:str):bool { return fs.exists(p) } fn main(){println(Bad("."))}'
    yield fs + 'fn main() { path="." moved=path println(fs.exists(path)) println(moved) }'
    yield 'import "std.cli"\nfn main(){println(cli.exists("."))}'
    yield 'fn main(){println(fs.exists("."))}'


def verify(work, stage, reference, cc):
    root = work / 'project'
    main = root / 'src' / 'main.ku'
    main.parent.mkdir(parents=True)
    main.write_text(ENTRY, encoding='utf-8')
    launcher = stage / 'bin/ku-stage5'
    out = work / 'portable'
    command(root, launcher, 'emit-c', main, '--root', root, '-o', out)
    plan = json.loads((out / 'link-plan.json').read_bytes())
    providers = [(u['unit']['builtin'][1], u['unit']['symbol']) for u in plan['providers']
                 if u['unit'].get('builtin', [''])[0] == 'std/fs.ku']
    if providers != [(19, 'KuBootstrapFsExists')]:
        raise ValueError(('not exactly one fs.exists provider', providers))
    if sha256((out / 'include/c_fs_exists.c').read_bytes()).hexdigest() != (
            '62837275488b690bb9eb486775c02f74a2f354ffac5949cd41b2f6e81174a700'):
        raise ValueError('fs.exists does not use the verified native implementation')
    if any((out / 'include' / f).exists() for f in ('c_fs_kind.c', 'c_fs_is_file.c')):
        raise ValueError('unrequested type predicate')
    checked = work / 'checked'
    command(root, cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
            '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include',
            *sorted(out.glob('provider-*/unit.c')), '-o', checked)
    cases(work / 'portable-files', work / 'portable-files', [checked])
    (root / 'bin').mkdir()
    moved = work / '搬移 目录'
    (moved / 'bin').mkdir(parents=True)
    products = []
    for compiler, flags, name in [(reference, ['--release', '--offline'], 'native'),
                                  (launcher, ['--root', root], 'bootstrap')]:
        artifact = root / 'bin' / name
        command(root, compiler, 'build', main, *flags, '-o', artifact)
        products.append(artifact.rename(moved / 'bin' / name))
    cases(moved / 'src', work, products)
    for source in rejections():
        main.write_text(source + '\n', encoding='utf-8')
        for compiler in (reference, launcher):
            command(root, compiler, 'check', main, negative=True)
        target = root / 'rejected'
        command(root, launcher, 'build', main, '-o', target, negative=True)
        if target.exists():
            raise ValueError('published a rejected program')
    for name, entry in [('ordinary', 'fn main(){ println(3) }'),
                        ('kind', 'import "std.fs"\nfn main():null! { println(fs.is_dir(".")) return ok(null) }')]:
        main.write_text(entry + '\n', encoding='utf-8')
        clean = work / name
        command(root, launcher, 'emit-c', main, '--root', root, '-o', clean)
        if ((clean / 'include/c_fs_exists.c').exists() or
                b'KuBootstrapFsExists' in (clean / 'link-plan.json').read_bytes()):
            raise ValueError(('unrequested fs.exists code', name))
    print('PASS fs.exists on-demand identity, native comparison, relocation and diagnostics')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku-exists-') as scratch:
        verify(Path(scratch).resolve(), options.stage.resolve(strict=True),
               options.ku.resolve(strict=True), options.cc)
