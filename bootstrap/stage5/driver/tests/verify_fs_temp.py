#!/usr/bin/env python3
"""Differential tests for linked fs.temp_dir / fs.temp_file and their build-time isolation."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile


METHODS = {'temp_dir': (21, 'KuBootstrapFsTempDir'), 'temp_file': (22, 'KuBootstrapFsTempFile')}
FS_ERROR = b'invalid path, object kind, size, conflict or filesystem error\n'
PARENT = '临时 文件'
PREFIX = '''import { cli, fs } from "std"
fn Real(&path: str): str! {
    if (path == "reject") fail "parent error"
    return ok(path.clone())
}
'''
MAIN = '''fn main(): null! {
    args = cli.args()?
    base = args[0].clone()
'''
END = '''    return ok(null)
}
'''


def sample(methods):
    # Match the driver expression fs.temp_dir(Real(base)?)?, with a second
    # checked call via a borrowed parent and an explicitly owned argument.
    outer, inner = methods[0], methods[-1]
    helper = 'fn another(&p: str): str! { t = fs.' + inner + '(p.clone())? return ok(t) }\n'
    parent = 'work' if len(methods) == 2 else 'base'
    return PREFIX + helper + MAIN + f'''    work = fs.{outer}(Real(base)?)?
    second = another({parent})?
    println(work)
    println(second)
''' + END


def command(cwd, *args, reject=False, reason=None):
    with tempfile.TemporaryDirectory(prefix='ku-stage-work-') as scratch:
        launcher = Path(args[0]).name == 'ku-stage5'
        env = dict(os.environ, TMPDIR=str(Path(scratch).resolve())) if launcher else None
        proc = subprocess.run(args, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=90)
        if launcher and any(Path(scratch).iterdir()):
            raise ValueError(('uncleaned build workspace', args[:2]))
    if reason and reason not in proc.stderr:
        raise ValueError(('wrong rejection', args[:2], reason, proc.stderr[:500]))
    if reject:
        if (proc.returncode not in (1, 2) or not proc.stderr or
                b'Sanitizer' in proc.stderr or b'runtime error:' in proc.stderr):
            raise ValueError(('expected rejection', args[:2], proc.returncode, proc.stderr[:300]))
    elif proc.returncode or proc.stderr:
        raise ValueError((args[:2], proc.returncode, proc.stderr[:400]))
    return proc.stdout


def inspect(emit, runtime, methods):
    plan = json.loads((emit / 'link-plan.json').read_bytes())
    actual = sorted((u['unit']['builtin'][1], u['unit']['symbol']) for u in plan['providers']
                    if u['unit'].get('builtin', [''])[0] == 'std/fs.ku')
    if actual != sorted(METHODS[m] for m in methods):
        raise ValueError(('unexpected or duplicate filesystem providers', actual))
    headers = emit / 'include'
    if not methods:
        if any((headers / n).exists() for n in ['fs_temp.h', 'c_fs_temp.c']):
            raise ValueError('unrequested temp runtime')
        return
    for name in ('fs_mutation.h', 'fs_temp.h', 'c_fs_kind.c', 'c_fs_temp.c'):
        if (headers / name).read_bytes() != (runtime / name).read_bytes():
            raise ValueError(('wrong dependency', name))
    if sha256((headers / 'c_fs_temp.c').read_bytes()).hexdigest() != (
            '91973e46189c71f87b5f7774d9110bcd61009f6d6bad6ace05ff1d91797a4bcf'):
        raise ValueError('expected the production filesystem temp implementation')


def exercise(program, data, cwd, methods):
    # Random names must not compare equal across runs. Check exact parent,
    # type, exclusivity, contents and permissions before deleting each object.
    base = data / PARENT
    base.mkdir(parents=True)
    (data / 'regular').write_bytes(b'unchanged')
    bad = ['', 'missing', 'regular', 'reject']
    if os.name == 'posix':
        (data / 'alias').symlink_to(PARENT, target_is_directory=True)
        bad += ['alias', 'alias/', 'alias/.']
    before = set(data.iterdir())
    for arg in bad + [PARENT, PARENT + '/', str(base)]:
        step = subprocess.run([program, arg], cwd=cwd, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=10)
        if arg in bad:
            expected = b'parent error\n' if arg == 'reject' else FS_ERROR
            if (step.returncode, step.stdout, step.stderr) != (1, b'', expected):
                raise ValueError((program, arg, step.returncode, step.stdout, step.stderr[:300]))
        else:
            names = step.stdout.decode().splitlines()
            if step.returncode or step.stderr or len(names) != 2 or names[0] == names[1]:
                raise ValueError((program, arg, step.returncode, names, step.stderr[:300]))
            created = []
            for index, (name, method) in enumerate(zip(names, (methods[0], methods[-1]))):
                raw = Path(name)
                parent = Path(names[0]) if index and len(methods) == 2 else Path(arg)
                if raw.parent != parent or not raw.name.startswith('.ku-'):
                    raise ValueError(('wrong returned path', name, parent))
                path = data / raw
                info = path.lstat()
                directory = method == 'temp_dir'
                if not (stat.S_ISDIR(info.st_mode) if directory else stat.S_ISREG(info.st_mode)):
                    raise ValueError(('wrong object type', method, path))
                if (not directory and info.st_size) or (os.name == 'posix' and info.st_mode & 0o077):
                    raise ValueError(('unexpected contents or permissions', path))
                created.append((path, directory))
            for path, directory in reversed(created):
                if directory:
                    path.rmdir()
                else:
                    path.unlink()
        if (set(data.iterdir()) != before or any(base.iterdir()) or
                (data / 'regular').read_bytes() != b'unchanged'):
            raise ValueError(('unexpected filesystem changes', program, arg))
    if os.name == 'posix':
        (data / 'alias').unlink()
    (data / 'regular').unlink()
    base.rmdir()


def verify(root, stage, ku, cc, methods):
    launcher = stage / 'bin/ku-stage5'
    source = root / 'src/main.ku'
    source.parent.mkdir(parents=True)
    code = sample(methods) if methods else 'fn main() { println(42) }\n'
    source.write_text(code, encoding='utf-8')
    emit = root / 'portable'
    command(root, launcher, 'emit-c', source, '--root', root, '-o', emit)
    inspect(emit, stage / 'bootstrap/stage5/runtime', methods)
    if not methods:
        return
    moved = root / '搬移 目录'
    (moved / 'bin').mkdir(parents=True)
    (root / 'bin').mkdir()
    for compiler, flags, label in [(ku, ['--release', '--offline'], 'native'),
                                   (launcher, ['--root', root, '--cc', cc], 'bootstrap')]:
        target = root / 'bin' / label
        output = command(root, compiler, 'build', source, *flags, '-o', target)
        if compiler == ku and b'native c ok:' not in output:
            raise ValueError('expected a native reference build')
        product = target.rename(moved / 'bin' / label)
        exercise(product, moved / 'src', root, methods)
    if len(methods) == 2:
        # Portable emit-c resolves from the working directory, without a locator.
        checked = root / 'checked'
        command(root, cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
                '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', emit / 'include',
                *sorted(emit.glob('provider-*/unit.c')), '-o', checked)
        data = root / 'cwd'
        exercise(checked, data, data, methods)
    print('PASS temp creation, relocation, failure and cleanup', methods)


def rejections(root, stage, ku):
    source = root / 'main.ku'
    launcher = stage / 'bin/ku-stage5'
    for method in METHODS:
        bad = ['fn main(): null! { a = fs.' + method + '(' + arg + ')? println(a) return ok(null) }'
               for arg in ['', '"a", "b"', '123']]
        bad.append('fn Bad(&p: str): str! { t = fs.' + method + '(p)? return ok(t) }\n'
                   'fn main(): null! { a = Bad(".")? println(a) return ok(null) }')
        bad.append('fn main(): null! { p = "." moved = p a = fs.' + method +
                   '(p)? println(a) println(moved) return ok(null) }')
        reasons = (b'linked_dependency_arity', b'linked_dependency_arity', None, b'linked_fs_borrow', None)
        for index, code in enumerate(bad):
            source.write_text('import "std.fs"\n' + code + '\n', encoding='utf-8')
            command(root, ku, 'check', source, reject=True)
            command(root, launcher, 'check', source, reject=True, reason=reasons[index])
            output = root / 'invalid'
            command(root, launcher, 'build', source, '-o', output, reject=True)
            if output.exists() or output.is_symlink():
                raise ValueError('published a rejected program')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    options = parser.parse_args()
    stage = options.stage.resolve(strict=True)
    ku = options.ku.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='ku-fs-temp-') as scratch:
        work = Path(scratch).resolve()
        for methods in [('temp_dir',), ('temp_file',), tuple(METHODS), ()]:
            verify(work / ('-'.join(methods) or 'ordinary'), stage, ku, options.cc, methods)
        rejections(work, stage, ku)
    print('PASS temp provider identities, ABI, on-demand use and rejections')
