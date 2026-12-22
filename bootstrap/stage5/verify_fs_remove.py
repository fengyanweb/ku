#!/usr/bin/env python3
"""Check the production removal providers, ABI, path binding and failure isolation."""
import argparse
from hashlib import sha256
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
CALLER = r'''
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef struct { uint8_t *ptr; size_t len; size_t capacity; uint8_t storage; } KuProjectionString;
typedef struct { KuProjectionString domain, code, message; } KuBootstrapError;
typedef struct { bool ok; uint8_t value; KuBootstrapError error; } KuBootstrapResultNull;
extern KuBootstrapResultNull KuBootstrapFsRemoveFile(const KuProjectionString *);
extern KuBootstrapResultNull KuBootstrapFsRemoveEmptyDir(const KuProjectionString *);

int main(int argc, char **argv) {
    assert(argc == 2);
    uint8_t bytes[32770];
    uint8_t saved[32770];
    size_t n = fread(bytes, 1, sizeof bytes, stdin);
    assert(n < sizeof bytes && !ferror(stdin));
    memcpy(saved, bytes, n);
    const KuProjectionString input = {bytes, n, 0, 0};
    KuBootstrapResultNull r = argv[1][0] == 'd'
        ? KuBootstrapFsRemoveEmptyDir(&input) : KuBootstrapFsRemoveFile(&input);
    assert(input.ptr == bytes && input.len == n && !input.storage && !memcmp(bytes, saved, n));
    assert(r.ok == (argv[1][1] == '+') && r.value == 0);
    if (r.ok) {
        assert(!r.error.message.ptr && !r.error.domain.ptr && !r.error.code.ptr);
    } else {
        assert(r.error.domain.len == 2 && !memcmp(r.error.domain.ptr, "fs", 2));
        assert(r.error.code.len == 16 && !memcmp(r.error.code.ptr, "operation_failed", 16));
        assert(r.error.message.len && !r.error.message.storage);
    }
    return 0;
}
'''


def exercise(binary, cwd, data):
    def check(mode, path):
        raw = path if isinstance(path, bytes) else os.fsencode(path)
        result = subprocess.run([binary, mode], input=raw, cwd=cwd, capture_output=True, timeout=10)
        if result.returncode or result.stdout or result.stderr:
            raise AssertionError((mode, raw[:72], result.returncode, result.stderr[:300]))

    regular = data / 'keep'
    regular.write_bytes(b'unchanged')
    empty = data / 'empty'
    empty.mkdir()
    nonempty = data / 'not-empty'
    nonempty.mkdir()
    guard = nonempty / 'guard'
    guard.write_bytes(b'keep')
    bad = [b'', b'missing', b'\xff', b'keep\0suffix', b'empty\0suffix', b'x' * 32769]
    if os.name == 'posix':
        (data / 'file-link').symlink_to(regular.name)
        (data / 'dir-link').symlink_to(empty.name, target_is_directory=True)
        (data / 'broken').symlink_to('missing')
        os.mkfifo(data / 'pipe')
        bad += ['file-link', 'dir-link', 'dir-link/', 'dir-link/.', 'broken', 'pipe']
    names = set(data.iterdir())
    for kind in ('f', 'd'):
        for raw in bad:
            check(kind + '-', raw)
    check('f-', empty.name)
    check('d-', regular.name)
    check('d-', nonempty.name)
    if (set(data.iterdir()) != names or regular.read_bytes() != b'unchanged' or
            guard.read_bytes() != b'keep' or not empty.is_dir()):
        raise AssertionError('a rejected removal changed the fixture')
    for absolute in (False, True):
        folder = data / '独立 目录'
        folder.mkdir()
        item = folder / '内容 文件'
        item.write_bytes(b'delete only this file')
        for mode, path in [('f', item), ('d', folder)]:
            arg = path if absolute else path.relative_to(data)
            check(mode + '+', arg)
            if path.exists() or path.is_symlink():
                raise AssertionError(('not removed', path))
            check(mode + '-', arg)
    if set(data.iterdir()) != names or guard.read_bytes() != b'keep':
        raise AssertionError('unexpected filesystem changes')


def prepare(args, scratch):
    runtime = args.runtime.resolve(strict=True)
    backend = args.core.resolve(strict=True) / 'src/backend'
    source = args.backend or (backend if (backend / 'c.rs').is_file() else runtime)
    copy_fs = runpy.run_path(str(HERE / 'copy_fs.py'))['copy_fs']
    inc = scratch / 'include'
    copy_fs(source, inc)
    copy_fs(inc, scratch / 'repacked')
    checked = scratch / 'repacked/c_fs_remove.c'
    if sha256(checked.read_bytes()).hexdigest() != (
            '63051e725b4441f403f2ae602b05789b26c9156d317626a329d2d4db88a49e5f'):
        raise AssertionError('unexpected remove implementation')
    with checked.open('ab') as modified:
        modified.write(b'\n')
    try:
        copy_fs(checked.parent, scratch / 'invalid')
    except ValueError as problem:
        if 'fs.remove_file' not in str(problem):
            raise
    else:
        raise AssertionError('accepted modified packaged runtime')
    for name in ('fs_mutation.h', 'fs_remove.h'):
        shutil.copyfile(HERE / 'runtime' / name, inc / name)
    shutil.copyfile(backend / 'c_fs_common.c', inc / 'c_fs_common.c')
    return inc


def verify(args, scratch, relocated):
    inc = prepare(args, scratch)
    locator = inc / 'c_fs_current_directory.c'
    prefix = ''
    if relocated:
        binding = (args.runtime / 'relative_fs.h').read_bytes()
        if sha256(binding).hexdigest() != '1dd10a77bafe87d136fd509c5e8ea50df8a2adc4f0782479e7ea2b4eabad0665':
            raise ValueError('unexpected filesystem locator')
        source = runpy.run_path(str(HERE / 'verify_fs_temp.py'))['LOCATOR']
        locator.write_bytes(source + binding)
        prefix = '#if defined(__linux__)\n#define _POSIX_C_SOURCE 200809L\n#define _XOPEN_SOURCE 700\n#endif\n'
    else:
        shutil.copyfile(args.core / 'src/backend/c_fs_current_directory.c', locator)
    flags = ['-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror', '-I', inc]
    if args.sanitizers:
        flags.extend(['-fsanitize=address,undefined', '-fno-sanitize-recover=all'])
    caller = scratch / 'caller.c'
    caller.write_text(CALLER, encoding='utf-8')
    units = [caller]
    for name, target in [('fs_remove_file.c', 'RemoveFile'), ('fs_remove_empty_dir.c', 'RemoveEmptyDir')]:
        body = (HERE / 'runtime' / name).read_text(encoding='utf-8')
        signature = '\ntypedef KuBootstrapResultNull (*Expected)(const KuProjectionString *);\n'
        signature += f'_Static_assert(_Generic(&KuBootstrapFs{target}, Expected:1, default:0), "ABI");\n'
        unit = scratch / name
        unit.write_text(prefix + body + signature, encoding='utf-8')
        units.append(unit)
    origin = scratch / 'initial'
    origin.mkdir()
    exe = 'remove.exe' if os.name == 'nt' else 'remove'
    subprocess.run([args.cc, *flags, *units, '-o', origin / exe], cwd=scratch, stdin=subprocess.DEVNULL,
                   timeout=45, check=True)
    cwd = scratch / 'caller'
    cwd.mkdir()
    moved = scratch / '移动 目录'
    (moved / 'bin').mkdir(parents=True)
    (moved / 'src').mkdir()
    binary = (origin / exe).rename(moved / 'bin' / exe)
    exercise(binary, cwd, moved / 'src' if relocated else cwd)
    print('PASS removal ABI, errors and effects', 'relocated' if relocated else 'working-directory')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--runtime', type=Path, required=True, help='installed Stage 5 runtime with relative_fs.h')
    parser.add_argument('--core', type=Path, required=True)
    parser.add_argument('--backend', type=Path, help='optional production src/backend for a new installation')
    parser.add_argument('--cc', default=os.getenv('CC', 'clang'))
    parser.add_argument('--sanitizers', action='store_true')
    args = parser.parse_args()
    for relocated in (False, True):
        with tempfile.TemporaryDirectory(prefix='ku-remove-') as root:
            verify(args, Path(root).resolve(), relocated)
