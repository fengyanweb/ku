#!/usr/bin/env python3
"""Check exclusive file moves, executable publication and per-program linking."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from verify_fs_temp import command, FS_ERROR


DIGEST = '33ee095051e0e2b8e7664cb11bce0f4aae96b70a80e1ba0d5c99a9b11cb02222'
ENTRY = '''import { cli, fs } from "std"
fn Move(&src:str, &dst:str): null! {
    fs.move_new(src.clone(), dst.clone())?
    return ok(null)
}
fn main(): null! {
    args = cli.args()?
    src = args[0].clone()
    dst = args[1].clone()
    if (args.len() == 2) {
        fs.move_new(src, dst.clone())?
    } else {
        Move(src, dst)?
    }
    println(src)
    return ok(null)
}
'''


def exercise(exe, data, cwd):
    def move(src, dst, success, *extra):
        proc = subprocess.run([exe, src, dst, *extra], stdin=subprocess.DEVNULL,
                              cwd=cwd, capture_output=True, timeout=12)
        actual = proc.returncode, proc.stdout, proc.stderr
        expected = (0, (str(src) + '\n').encode(), b'') if success else (1, b'', FS_ERROR)
        if actual != expected or any(data.rglob('.ku-*')):
            raise AssertionError((exe, src, dst, actual, expected))

    data.mkdir()
    src = data / '源 文件'
    folder = data / '目录'
    folder.mkdir()
    out = folder / '发布 程序'
    for payload in [b'', b'\xff\x00\n', b'X' * 1_000_001]:
        src.write_bytes(payload)
        src.chmod(0o755)
        before = src.stat()
        move(src.name, out.relative_to(data), True)
        if src.exists() or out.is_symlink() or out.read_bytes() != payload:
            raise AssertionError('wrong file published')
        if out.stat().st_ino != before.st_ino or out.stat().st_mode != before.st_mode:
            raise AssertionError('move must preserve identity and permissions')
        src.write_bytes(b'keep')
        move(src, out, False)
        if src.read_bytes() != b'keep' or out.read_bytes() != payload:
            raise AssertionError('destination conflict replaced or removed a file')
        out.unlink()
    move(src, out, True, 'forward')
    if src.exists() or out.read_bytes() != b'keep':
        raise AssertionError('explicitly cloned input failed')
    move(out, src, True)
    # Both Stage0 and the standalone program delegate to the platform's
    # exclusive rename. On Darwin renaming a file to itself is a no-op.
    inode = src.stat().st_ino
    move(src, src, sys.platform == 'darwin')
    if src.stat().st_ino != inode or src.read_bytes() != b'keep':
        raise AssertionError('same path changed file identity or contents')
    failures = [('missing', out), (folder, out), (src, folder), (src, 'absent/path')]
    if os.name == 'posix':
        link = data / 'link'
        link.symlink_to(src.name)
        broken = data / 'broken'
        broken.symlink_to('absent')
        failures += [(link, out), (src, broken)]
    before = set(data.iterdir())
    for a, b in failures:
        move(a, b, False)
    if set(data.iterdir()) != before or any(folder.iterdir()) or src.read_bytes() != b'keep':
        raise AssertionError('failed move changed a path')
    if os.name == 'posix' and (os.readlink(link) != src.name or os.readlink(broken) != 'absent'):
        raise AssertionError('failed move replaced a symlink')


def verify(root, stage, ku, cc, sanitize):
    app = root / 'src/main.ku'
    app.parent.mkdir()
    app.write_text(ENTRY, encoding='utf-8')
    launcher = stage / 'bin/ku-stage5'
    dest = root / 'portable'
    command(root, launcher, 'emit-c', app, '--root', root, '-o', dest)
    plan = json.loads((dest / 'link-plan.json').read_bytes())
    fs = [p['unit'] for p in plan['providers'] if p['unit'].get('builtin', [''])[0] == 'std/fs.ku']
    if fs != [{'builtin': ['std/fs.ku', 27], 'symbol': 'KuBootstrapFsMoveNew'}]:
        raise ValueError(('unexpected provider', fs))
    inc = dest / 'include'
    if sha256((inc / 'c_fs_move.c').read_bytes()).hexdigest() != DIGEST:
        raise ValueError('unexpected move runtime')
    for name in ('c_fs_kind.c', 'c_fs_move.c', 'fs_mutation.h'):
        if (inc / name).read_bytes() != (stage / 'bootstrap/stage5/runtime' / name).read_bytes():
            raise ValueError(name)
    if any((inc / name).exists() for name in ('c_fs_copy.c', 'c_fs_publish.c')):
        raise ValueError('unused dependency')
    if sanitize:
        exe = root / 'sanitized'
        command(root, cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-pedantic-errors', '-Werror',
                '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', inc,
                *sorted(dest.glob('provider-*/unit.c')), '-o', exe)
        data = root / 'current'
        exercise(exe, data, data)
    (root / 'bin').mkdir()
    for compiler, flags, label in [(ku, ['--release', '--offline'], 'reference'),
                                   (launcher, ['--root', root, '--cc', cc], 'bootstrap')]:
        target = root / 'bin' / label
        log = command(root, compiler, 'build', app, *flags, '-o', target)
        if compiler == ku and b'native c ok:' not in log:
            raise AssertionError('expected a native reference program')
        relocated = root / ('搬移 ' + label)
        (relocated / 'bin').mkdir(parents=True)
        program = target.rename(relocated / 'bin' / label)
        exercise(program, relocated / 'src', root)
    for label, program in [('plain', 'fn main(){ println(42) }'),
                           ('copy', 'import "std.fs"\nfn main():null! { fs.copy_new("a","b")? return ok(null) }')]:
        app.write_text(program + '\n', encoding='utf-8')
        clean = root / label
        command(root, launcher, 'emit-c', app, '--root', root, '-o', clean)
        if (clean / 'include/c_fs_move.c').exists() or b'KuBootstrapFsMoveNew' in (clean / 'link-plan.json').read_bytes():
            raise AssertionError('unrequested move provider')
    bad = [('fn main(): null! { fs.move_new(' + args + ')? return ok(null) }', reason)
           for args, reason in [('"a"', b'linked_dependency_arity'),
                                ('"a","b","c"', b'linked_dependency_arity'),
                                ('1,"b"', None), ('"a",2', None)]]
    for args in ['p,"b"', '"a",p']:
        bad.append(('fn Bad(&p: str): null! { fs.move_new(' + args + ')? return ok(null) }\n'
                    'fn main(): null! { Bad("z")? return ok(null) }', b'linked_fs_borrow'))
    bad.append(('fn main(): null! { p="a" other=p fs.move_new(p,"b")? println(other) return ok(null) }', None))
    for code, reason in bad:
        app.write_text('import "std.fs"\n' + code + '\n', encoding='utf-8')
        command(root, ku, 'check', app, reject=True)
        command(root, launcher, 'check', app, reject=True, reason=reason)
        path = root / 'invalid'
        command(root, launcher, 'build', app, '-o', path, reject=True)
        if path.exists() or path.is_symlink():
            raise AssertionError('published a rejected program')
    print('PASS move_new no-replace, identity, executable mode, relocation, demand linking and rejections')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku-move-cli-') as scratch:
        verify(Path(scratch).resolve(), args.stage.resolve(strict=True),
               args.ku.resolve(strict=True), args.cc, args.sanitize)
