#!/usr/bin/env python3
"""Compare checked cleanup in reference native and self-hosted, relocated programs."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

from verify_fs_temp import command, FS_ERROR


METHODS = {'remove_file': (23, 'KuBootstrapFsRemoveFile'),
           'remove_empty_dir': (24, 'KuBootstrapFsRemoveEmptyDir')}
LIFETIME = '''import "std.fs"
fn Remove(&path: str): null! {
    fs.remove_file(path.clone())?
    return ok(null)
}
fn main(): null! {
    dir = fs.temp_dir("临时 目录")?
    item = fs.temp_file(dir)?
    Remove(item)?
    fs.remove_empty_dir(dir)?
    println("clean")
    return ok(null)
}
'''


def sample(method):
    if method == 'lifetime':
        return LIFETIME
    if method == 'ordinary':
        return 'fn main() { println(42) }\n'
    return '''import { cli, fs } from "std"
fn main(): null! {
    args = cli.args()?
    path = args[0].clone()
    fs.''' + method + '''(path)?
    println(path)
    return ok(null)
}
'''


def inspect(emit, runtime, method):
    plan = json.loads((emit / 'link-plan.json').read_bytes())
    actual = sorted((e['unit']['builtin'][1], e['unit']['symbol']) for e in plan['providers']
                    if e['unit'].get('builtin', [''])[0] == 'std/fs.ku')
    expected = []
    if method in METHODS:
        expected.append(METHODS[method])
    if method == 'lifetime':
        expected = [(21, 'KuBootstrapFsTempDir'), (22, 'KuBootstrapFsTempFile'), *METHODS.values()]
    if actual != expected:
        raise ValueError(('wrong provider identities', actual, expected))
    include = emit / 'include'
    if not expected:
        if (include / 'c_fs_remove.c').exists() or (include / 'fs_remove.h').exists():
            raise ValueError('unrequested removal runtime')
        return
    for name in ('c_fs_remove.c', 'c_fs_kind.c', 'fs_mutation.h', 'fs_remove.h'):
        if (include / name).read_bytes() != (runtime / name).read_bytes():
            raise ValueError(('changed removal runtime', name))
    if method in METHODS and (include / 'c_fs_temp.c').exists():
        raise ValueError('unrequested temp runtime')


def exercise(binary, data, cwd, method):
    def invoke(argv, success=None):
        proc = subprocess.run([binary, *argv], cwd=cwd, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=10)
        expected = (1, b'', FS_ERROR) if success is None else (0, success, b'')
        actual = proc.returncode, proc.stdout, proc.stderr
        if actual != expected:
            raise AssertionError((binary, argv, actual, expected))
        return actual

    if method == 'lifetime':
        isolated = data / '临时 目录'
        isolated.mkdir()
        guard = isolated / 'preserve.txt'
        guard.write_bytes(b'preserve')
        result = [invoke([], b'clean\n') for _ in range(2)]
        if set(isolated.iterdir()) != {guard} or guard.read_bytes() != b'preserve':
            raise AssertionError('unexpected cleanup side effect or residue')
        return result

    regular = data / 'present'
    regular.write_bytes(b'keep')
    folder = data / 'nonempty'
    folder.mkdir()
    guard = folder / 'guard'
    guard.write_bytes(b'unchanged')
    empty = data / 'empty'
    empty.mkdir()
    failures = ['', 'missing', folder.name, empty.name if method == 'remove_file' else regular.name]
    if os.name == 'posix':
        (data / 'file-link').symlink_to(regular.name)
        (data / 'directory-link').symlink_to(empty.name, target_is_directory=True)
        failures += ['file-link', 'directory-link', 'directory-link/', 'directory-link/.']
    before = set(data.iterdir())
    result = [invoke([arg]) for arg in failures]
    if (set(data.iterdir()) != before or regular.read_bytes() != b'keep' or
            guard.read_bytes() != b'unchanged' or not empty.is_dir()):
        raise AssertionError('a rejected removal changed the fixtures')
    name = '要移除的 文件'
    target = data / name
    if method == 'remove_file':
        target.write_bytes(b'remove only this')
    else:
        target.mkdir()
    result.append(invoke([name], (name + '\n').encode('utf-8')))
    if target.exists() or target.is_symlink() or set(data.iterdir()) != before:
        raise AssertionError('incorrect effects on successful removal')
    result.append(invoke([name]))
    return result


def verify(root, stage, ku, cc, method):
    source = root / 'src/main.ku'
    source.parent.mkdir(parents=True)
    source.write_text(sample(method), encoding='utf-8')
    driver = stage / 'bin/ku-stage5'
    emit = root / 'emit'
    command(root, driver, 'emit-c', source, '--root', root, '-o', emit)
    inspect(emit, stage / 'bootstrap/stage5/runtime', method)
    if method == 'ordinary':
        return
    (root / 'bin').mkdir()
    results = []
    for compiler, flags, label in [(ku, ['--offline', '--release'], 'native'),
                                   (driver, ['--root', root, '--cc', cc], 'bootstrap')]:
        target = root / 'bin' / label
        log = command(root, compiler, 'build', source, *flags, '-o', target)
        if compiler == ku and b'native c ok:' not in log:
            raise ValueError('expected native C reference')
        moved = root / ('搬移 ' + label)
        (moved / 'bin').mkdir(parents=True)
        (moved / 'src').mkdir()
        program = target.rename(moved / 'bin' / label)
        results.append(exercise(program, moved / 'src', root, method))
    if results[0] != results[1]:
        raise ValueError(('differential mismatch', method, results))
    print('PASS fs removal relocation, effects and errors', method)


def negatives(root, stage, ku):
    driver = stage / 'bin/ku-stage5'
    source = root / 'main.ku'
    out = root / 'rejected'
    for method in METHODS:
        call = 'fs.' + method
        bad = [
            (call + '()?', b'linked_dependency_arity'),
            (call + '("a", "b")?', b'linked_dependency_arity'),
            (call + '(17)?', None),
            ('path="never" original=path ' + call + '(path)? println(original)', None),
        ]
        invalid = [('fn main(): null! { ' + body + ' return ok(null) }', reason) for body, reason in bad]
        invalid.append(('fn Bad(&p: str): null! { ' + call + '(p)? return ok(null) }\n'
                        'fn main(): null! { Bad("never")? return ok(null) }', b'linked_fs_borrow'))
        for code, reason in invalid:
            source.write_text('import "std.fs"\n' + code + '\n', encoding='utf-8')
            command(root, ku, 'check', source, reject=True)
            command(root, driver, 'check', source, reject=True, reason=reason)
            command(root, driver, 'build', source, '-o', out, reject=True)
            if out.exists() or out.is_symlink():
                raise AssertionError('published a rejected program')
    print('PASS removal arity, type, moved value and borrowed argument rejections')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    options = parser.parse_args()
    stage = options.stage.resolve(strict=True)
    ku = options.ku.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='ku-remove-cli-') as scratch:
        root = Path(scratch).resolve()
        for method in (*METHODS, 'lifetime', 'ordinary'):
            verify(root / method, stage, ku, options.cc, method)
        negatives(root, stage, ku)
