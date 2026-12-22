#!/usr/bin/env python3
"""Exercise the two Stage 5 temporary-path C providers with and without relocation."""
import argparse
from hashlib import sha256
import os
from pathlib import Path
import re
import runpy
import shutil
import stat
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
CALLER = r'''
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>

typedef struct { uint8_t *ptr; size_t len; size_t capacity; uint8_t storage; } KuProjectionString;
typedef struct { KuProjectionString domain, code, message; } KuBootstrapError;
typedef struct { bool ok; KuProjectionString value; KuBootstrapError error; } KuBootstrapResult_KuProjectionString;
extern KuBootstrapResult_KuProjectionString KuBootstrapFsTempDir(const KuProjectionString *);
extern KuBootstrapResult_KuProjectionString KuBootstrapFsTempFile(const KuProjectionString *);

int main(int argc, char **argv) {
    assert(argc == 2);
    uint8_t path[32770];
    size_t n = fread(path, 1, sizeof path, stdin);
    assert(n < sizeof path && !ferror(stdin));
    const KuProjectionString parent = {path, n, 0, 0};
    KuBootstrapResult_KuProjectionString r =
        argv[1][0] == 'd' ? KuBootstrapFsTempDir(&parent) : KuBootstrapFsTempFile(&parent);
    if (argv[1][1] == '-') {
        assert(!r.ok && !r.value.ptr && !r.value.len && !r.value.capacity && !r.value.storage);
        assert(r.error.domain.len == 2 && !memcmp(r.error.domain.ptr, "fs", 2));
        assert(r.error.code.len == 16 && !memcmp(r.error.code.ptr, "operation_failed", 16));
        assert(r.error.message.len && !r.error.message.storage);
        return 0;
    }
    assert(r.ok && r.value.ptr && r.value.storage == 1 && r.value.capacity > r.value.len);
    assert(r.value.len > n && !memcmp(r.value.ptr, path, n));
    assert(!r.error.code.ptr && !r.error.domain.ptr && !r.error.message.ptr);
    for (size_t i = 0; i < r.value.len; ++i) printf("%02x", (unsigned)r.value.ptr[i]);
    free(r.value.ptr);
    return 0;
}
'''

# The test only overrides allocation of the returned name and the descriptor
# close in the private translation unit below. Real provider units are intact.
ROLLBACK = r'''
#if defined(__APPLE__)
#define _DARWIN_C_SOURCE
#endif
#if !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include "fs_mutation.h"
#include <assert.h>
#include <unistd.h>
static int reject_name = 1;
static int attempts = 0;
static int closed = 0;
static void *checked_alloc(size_t n) {
    ++attempts;
    return reject_name ? NULL : malloc(n);
}
static int failed_close(int fd) {
    int rc = close(fd);
    assert(rc == 0);
    ++closed;
    return -1;
}
#define malloc checked_alloc
#define close failed_close
#include "fs_temp_file.c"
#include "fs_temp_dir.c"
#undef malloc
#undef close

int main(void) {
    KuProjectionString base = ku_string_static((const uint8_t *)"private", 7);
    assert(!KuBootstrapFsTempDir(&base).ok);
    assert(!KuBootstrapFsTempFile(&base).ok);
    assert(attempts == 2 && !closed);
    reject_name = 0;
    assert(!KuBootstrapFsTempFile(&base).ok);
    assert(attempts == 3 && closed == 1);
    return 0;
}
'''

LOCATOR = b'''#if defined(__APPLE__)
#include <mach-o/dyld.h>
#endif
#if !defined(_WIN32)
#include <unistd.h>
#endif
static KuString ku_fs_base_locator(void) {
    return ku_string_static((const uint8_t *)"../src", 6);
}
'''


def test_paths(tool, cwd, base):
    parent = base / '测试 目录'
    parent.mkdir()
    regular = base / 'existing'
    regular.write_bytes(b'unchanged')
    bad = [b'', b'absent', b'existing', b'\xff', b'.\x00/extra', b'x' * 32769]
    if os.name == 'posix':
        (base / 'alias').symlink_to(parent)
        bad.extend([b'alias', b'alias/', b'alias/.'])
    else:
        bad.append(b'C:')

    def invoke(mode, raw):
        return subprocess.run([tool, mode], cwd=cwd, input=raw, capture_output=True,
                              check=True, timeout=10).stdout

    for kind in ('d', 'f'):
        for raw in bad:
            if invoke(kind + '-', raw):
                raise AssertionError('unexpected output on failure')
    created = set()
    for spelling in (parent.name, parent.name + '/', str(parent)):
        for kind in ('d', 'f'):
            raw = invoke(kind + '+', spelling.encode('utf8'))
            result = Path(bytes.fromhex(raw.decode('ascii')).decode('utf8'))
            path = base / result
            pattern = r'\.ku-[0-9a-f]{16}' if os.name == 'nt' else r'\.ku-[A-Za-z0-9]{6}'
            if path.parent != parent or path in created or not re.fullmatch(pattern, path.name):
                raise AssertionError(('unexpected temporary name', result))
            info = path.lstat()
            if not (stat.S_ISDIR(info.st_mode) if kind == 'd' else stat.S_ISREG(info.st_mode) and not info.st_size):
                raise AssertionError(('unexpected object', path))
            if os.name == 'posix' and info.st_mode & 0o077:
                raise AssertionError(('non-private mode', oct(info.st_mode)))
            created.add(path)
    for path in created:
        if path.is_dir():
            path.rmdir()
        else:
            path.unlink()
    if regular.read_bytes() != b'unchanged' or list(parent.iterdir()):
        raise AssertionError('unexpected change to fixture')


def run(args, root, relocated):
    runtime = args.runtime.resolve()
    backend = args.core.resolve() / 'src/backend'
    includes = root / 'include'
    source = backend if (backend / 'c.rs').is_file() else runtime
    copy_fs = runpy.run_path(str(HERE / 'copy_fs.py'))['copy_fs']
    copy_fs(source, includes)
    # The same locked bytes must also work when repackaged without c.rs.
    copy_fs(includes, root / 'copy')
    if (includes / 'c_fs_temp.c').read_bytes() != (root / 'copy/c_fs_temp.c').read_bytes():
        raise AssertionError('runtime changed during repackaging')
    with (root / 'copy/c_fs_temp.c').open('ab') as edited:
        edited.write(b'\n')
    try:
        copy_fs(root / 'copy', root / 'mismatch')
    except ValueError as error:
        if 'fs.temp_dir' not in str(error):
            raise
    else:
        raise AssertionError('changed runtime accepted')
    shutil.copyfile(backend / 'c_fs_common.c', includes / 'c_fs_common.c')
    shutil.copyfile(runtime / 'fs_mutation.h', includes / 'fs_mutation.h')
    shutil.copyfile(HERE / 'runtime/fs_temp.h', includes / 'fs_temp.h')
    locator = includes / 'c_fs_current_directory.c'
    prefix = ''
    if relocated:
        binding = (runtime / 'relative_fs.h').read_bytes()
        if sha256(binding).hexdigest() != '1dd10a77bafe87d136fd509c5e8ea50df8a2adc4f0782479e7ea2b4eabad0665':
            raise ValueError('unexpected filesystem locator')
        locator.write_bytes(LOCATOR + binding)
        prefix = '#if defined(__linux__)\n#define _POSIX_C_SOURCE 200809L\n#define _XOPEN_SOURCE 700\n#endif\n'
    else:
        shutil.copyfile(backend / 'c_fs_current_directory.c', locator)
    flags = ['-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror', '-I', includes]
    link_flags = []
    if args.sanitizers:
        link_flags.append('-fsanitize=address,undefined')
        flags.extend([*link_flags, '-fno-sanitize-recover=all'])

    def compile_unit(name, source_text):
        source_file = root / (name + '.c')
        source_file.write_text(source_text, encoding='utf8')
        obj = root / (name + '.o')
        subprocess.run([args.cc, *flags, '-c', source_file, '-o', obj], cwd=root, check=True, timeout=40)
        return obj

    objects = [compile_unit('caller', CALLER)]
    for kind in ('dir', 'file'):
        name = 'fs_temp_' + kind
        content = (HERE / 'runtime' / (name + '.c')).read_text(encoding='utf8')
        signature = '\ntypedef KuBootstrapResult_KuProjectionString (*Expected)(const KuProjectionString *);\n'
        signature += f'_Static_assert(_Generic(&KuBootstrapFsTemp{kind.title()}, Expected:1, default:0), "ABI");\n'
        objects.append(compile_unit(name, prefix + content + signature))
    build = root / 'build'
    (build / 'bin').mkdir(parents=True)
    (build / 'src').mkdir()
    binary = 'test.exe' if os.name == 'nt' else 'test'
    subprocess.run([args.cc, *link_flags, *objects, '-o', build / 'bin' / binary], cwd=root, check=True, timeout=40)
    target = root / 'moved project'
    build.rename(target)
    cwd = root / 'caller'
    cwd.mkdir()
    base = target / 'src' if relocated else cwd
    test_paths(target / 'bin' / binary, cwd, base)
    if os.name == 'posix' and not relocated:
        (cwd / 'private').mkdir()
        obj = compile_unit('rollback', ROLLBACK)
        subprocess.run([args.cc, *link_flags, obj, '-o', root / 'rollback'], cwd=root, check=True, timeout=40)
        subprocess.run([root / 'rollback'], cwd=cwd, check=True, timeout=10)
        if list((cwd / 'private').iterdir()):
            raise AssertionError('failed creation leaked a file')
    if any(root.rglob('.ku-*')):
        raise AssertionError('unexpected temporary path')
    print('PASS fs.temp_file and fs.temp_dir', 'relocated' if relocated else 'working-directory')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--core', type=Path, required=True)
    parser.add_argument('--runtime', type=Path, required=True, help='installed Stage 5 runtime with relative_fs.h')
    parser.add_argument('--cc', default=os.getenv('CC', 'clang'))
    parser.add_argument('--sanitizers', action='store_true')
    args = parser.parse_args()
    for relocated in (False, True):
        with tempfile.TemporaryDirectory(prefix='ku-fs-temp-') as tmp:
            run(args, Path(tmp).resolve(), relocated)


if __name__ == '__main__':
    main()
