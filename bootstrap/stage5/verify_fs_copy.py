#!/usr/bin/env python3
"""Validate Stage 5's copy_new ABI and the exact reviewed, bounded binary copy implementation."""
import argparse
from hashlib import sha256
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
DIGEST = '223871a023f4490ba5de12bf687d369e40eca39cf7f4857204ee1123deed8335'
CALLER = r'''
#include "fs_copy_new.c"
#include <assert.h>

typedef KuBootstrapResultNull (*Expected)(const KuProjectionString *, const KuProjectionString *);
_Static_assert(_Generic(&KuBootstrapFsCopyNew, Expected:1, default:0), "copy_new ABI");

static void check(KuProjectionString src, KuProjectionString dst, bool ok) {
    KuResult_null result = KuBootstrapFsCopyNew(&src, &dst);
    assert(result.ok == ok && !result.value);
    if (!ok) {
        assert(result.error.domain.len == 2 && !memcmp(result.error.domain.ptr, "fs", 2));
        assert(result.error.code.len == 16 && !memcmp(result.error.code.ptr, "operation_failed", 16));
        assert(result.error.message.len && !result.error.message.storage);
    } else {
        assert(!result.error.domain.ptr && !result.error.code.ptr && !result.error.message.ptr);
    }
}

int main(int argc, char **argv) {
    assert(argc == 4);
    KuString a = ku_string_static((const uint8_t *)argv[2], strlen(argv[2]));
    KuString b = ku_string_static((const uint8_t *)argv[3], strlen(argv[3]));
    if (argv[1][0] == 'i') {
        check(ku_string_static((const uint8_t *)"raw\0more", 8), b, false);
        check(a, ku_string_static((const uint8_t *)"new\0more", 8), false);
        check(ku_string_static((const uint8_t *)"\xff", 1), b, false);
        check(a, ku_string_static((const uint8_t *)"\xff", 1), false);
        return 0;
    }
    check(a, b, argv[1][0] == '+');
    return 0;
}
'''

# A separate test-only translation unit injects allocator and publication
# failures. Never edit the reviewed sources or intercept calls on the host.
FAULT = r'''
#if defined(__APPLE__)
#define _DARWIN_C_SOURCE
#endif
#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <fcntl.h>
#include <stdlib.h>
#include <unistd.h>
static int inject_oom = 1;
static int exhausted = 0;
static int conflicts = 0;
static void *limited(size_t n) {
    if (inject_oom && n == 32769) { ++exhausted; return NULL; }
    return malloc(n);
}
static int competing_link(const char *src, const char *dst) {
    ++conflicts;
    int fd = open(dst, O_WRONLY | O_CREAT | O_EXCL, 0600);
    assert(fd >= 0);
    assert(write(fd, "won", 3) == 3);
    assert(close(fd) == 0);
    return link(src, dst);
}
#define malloc limited
#define link competing_link
#include "fs_copy_new.c"
#undef link
#undef malloc
int main(void) {
    KuString a = ku_string_static((const uint8_t *)"payload", 7);
    KuString b = ku_string_static((const uint8_t *)"result", 6);
    assert(!KuBootstrapFsCopyNew(&a, &b).ok);
    assert(exhausted == 1 && !conflicts && access("result", F_OK) == -1);
    inject_oom = 0;
    assert(!KuBootstrapFsCopyNew(&a, &b).ok);
    assert(conflicts == 1);
    return 0;
}
'''


def prepare(args, root):
    backend = args.core / 'src/backend'
    source = args.backend or (backend if (backend / 'c.rs').is_file() else args.runtime)
    copy_fs = runpy.run_path(str(HERE / 'copy_fs.py'))['copy_fs']
    inc = root / 'include'
    copy_fs(source, inc)
    copy_fs(inc, root / 'repacked')
    packaged = root / 'repacked/c_fs_copy.c'
    if sha256(packaged.read_bytes()).hexdigest() != DIGEST:
        raise ValueError('copy runtime differs from production')
    with packaged.open('ab') as tampered:
        tampered.write(b'\n')
    try:
        copy_fs(packaged.parent, root / 'bad')
    except ValueError as exc:
        if 'fs.copy_new' not in str(exc):
            raise
    else:
        raise AssertionError('accepted unreviewed copy implementation')
    for name in ('fs_mutation.h', 'fs_copy_new.c'):
        shutil.copyfile(HERE / 'runtime' / name, inc / name)
    shutil.copyfile(backend / 'c_fs_common.c', inc / 'c_fs_common.c')
    return inc


def check_data(binary, cwd, data):
    def call(flag, source, target):
        step = subprocess.run([binary, flag, source, target], cwd=cwd, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=10)
        if step.returncode or step.stdout or step.stderr:
            raise ValueError((flag, source, target, step.returncode, step.stderr[:300]))
        if any(data.rglob('.ku-*')):
            raise AssertionError('temporary output not removed')

    raw = data / 'raw'
    raw.write_bytes(b'keep\0\xff')
    out = data / 'new'
    (data / 'folder').mkdir()
    (data / 'existing').write_bytes(b'original')
    bad = [('', 'new'), ('raw', ''), ('missing', 'new'), ('folder', 'new'),
           ('raw', 'existing'), ('raw', 'raw'), ('raw', 'folder'), ('raw', 'missing/new')]
    if os.name == 'posix':
        (data / 'link').symlink_to('raw')
        (data / 'dangling').symlink_to('missing')
        os.mkfifo(data / 'fifo')
        bad += [('link', 'new'), ('fifo', 'new'), ('raw', 'dangling'), ('raw', 'link')]
    before = set(data.iterdir())
    call('i', 'raw', 'new')
    for source, target in bad:
        call('-', source, target)
    if set(data.iterdir()) != before or (data / 'existing').read_bytes() != b'original' or raw.read_bytes() != b'keep\0\xff':
        raise AssertionError('failed copy changed inputs or existing output')
    for content in (b'', b'\xff\x00\r\n', bytes(range(256)) * 3906 + b'a' * 64):
        raw.write_bytes(content)
        call('+', raw.name, out.name)
        if out.is_symlink() or out.samefile(raw) or out.read_bytes() != content:
            raise AssertionError('wrong payload or link instead of copy')
        out.unlink()
    raw.write_bytes(b'x' * 1000001)
    call('-', raw, out)
    if out.exists() or out.is_symlink():
        raise AssertionError('oversized source published a prefix')


def verify(args, root, relocated):
    inc = prepare(args, root)
    locator = inc / 'c_fs_current_directory.c'
    prefix = ''
    if relocated:
        binding = (args.runtime / 'relative_fs.h').read_bytes()
        if sha256(binding).hexdigest() != '1dd10a77bafe87d136fd509c5e8ea50df8a2adc4f0782479e7ea2b4eabad0665':
            raise ValueError('unexpected filesystem locator')
        locator.write_bytes(runpy.run_path(str(HERE / 'verify_fs_temp.py'))['LOCATOR'] + binding)
        prefix = '#if defined(__linux__)\n#define _POSIX_C_SOURCE 200809L\n#define _XOPEN_SOURCE 700\n#endif\n'
    else:
        shutil.copyfile(args.core / 'src/backend/c_fs_current_directory.c', locator)
    flags = ['-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror', '-I', inc]
    if args.sanitizers:
        flags += ['-fsanitize=address,undefined', '-fno-sanitize-recover=all']

    def build(label, body):
        source = root / (label + '.c')
        source.write_text(body, encoding='utf-8')
        exe = root / (label + ('.exe' if os.name == 'nt' else ''))
        subprocess.run([args.cc, *flags, source, '-o', exe], cwd=root, check=True,
                       stdin=subprocess.DEVNULL, timeout=45)
        return exe

    cwd = root / 'caller'
    cwd.mkdir()
    moved = root / '移动 目录'
    (moved / 'bin').mkdir(parents=True)
    (moved / 'src').mkdir()
    app = build('copy', prefix + CALLER)
    binary = app.rename(moved / 'bin' / app.name)
    check_data(binary, cwd, moved / 'src' if relocated else cwd)
    if not relocated and os.name == 'posix':
        test = build('fault', FAULT)
        private = root / 'conflict'
        private.mkdir()
        (private / 'payload').write_bytes(b'p' * 32768)
        subprocess.run([test], cwd=private, stdin=subprocess.DEVNULL, timeout=10, check=True)
        if set(p.name for p in private.iterdir()) != {'payload', 'result'} or (private / 'result').read_bytes() != b'won':
            raise AssertionError('conflict changed the winning file or left a temporary output')
    print('PASS copy ABI, byte bounds and cleanup', 'relocated' if relocated else 'working-directory')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--runtime', type=Path, required=True)
    parser.add_argument('--core', type=Path, required=True)
    parser.add_argument('--backend', type=Path)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitizers', action='store_true')
    opts = parser.parse_args()
    for relocated in (False, True):
        with tempfile.TemporaryDirectory(prefix='ku-copy-') as folder:
            verify(opts, Path(folder).resolve(), relocated)
