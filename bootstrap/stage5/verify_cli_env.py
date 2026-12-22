#!/usr/bin/env python3
"""Exercise the synchronous env provider with a synthetic child environment only."""
import argparse
from hashlib import sha256
import os
from pathlib import Path
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
HARNESS = r'''
#if defined(__APPLE__) && !defined(_DARWIN_C_SOURCE)
#define _DARWIN_C_SOURCE
#endif
#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include <assert.h>
#include <stdlib.h>
#if !defined(_WIN32)
#include <pthread.h>
#endif

static int reject_allocations = 0;
static void *allocate(size_t size) {
    return reject_allocations ? NULL : malloc(size);
}
#define malloc allocate
#include "cli_env.c"
#undef malloc

typedef KuBootstrapResult_KuProjectionString (*Expected)(const KuProjectionString *);
_Static_assert(_Generic(&KuBootstrapCliEnv, Expected:1, default:0), "env ABI");

static KuProjectionString key(const char *s) {
    return ku_string_static((const uint8_t *)s, strlen(s));
}

static void failure(KuProjectionString k, const char *code) {
    KuResult_str r = KuBootstrapCliEnv(&k);
    assert(!r.ok && !r.value.ptr && !r.value.storage && !r.value.len && !r.value.capacity);
    assert(r.error.domain.len == 3 && !memcmp(r.error.domain.ptr, "cli", 3));
    assert(r.error.code.len == strlen(code) && !memcmp(r.error.code.ptr, code, strlen(code)));
    assert(r.error.message.len && !r.error.message.storage);
}

static void success(const char *name, const uint8_t *text, size_t size) {
    const KuProjectionString k = key(name);
    KuResult_str r = KuBootstrapCliEnv(&k);
    KuResult_str s = KuBootstrapCliEnv(&k);
    assert(r.ok && s.ok && r.value.ptr && s.value.ptr && r.value.ptr != s.value.ptr);
    assert(r.value.storage == KU_STRING_OWNED && s.value.storage == KU_STRING_OWNED);
    assert(r.value.len == size && r.value.capacity == size+1 && !r.value.ptr[size]);
    assert(!r.error.message.ptr && !r.error.domain.ptr && !r.error.code.ptr);
    assert(!memcmp(r.value.ptr, text, size));
    free(r.value.ptr);
    assert(s.value.len == size && !memcmp(s.value.ptr, text, size));
    free(s.value.ptr);
}

#if !defined(_WIN32)
static void *outside_entry(void *ignored) {
    (void)ignored;
    failure(key("KU_TEST_VALUE"), "unavailable");
    return NULL;
}
#endif

int main(void) {
    const KuProjectionString test = key("KU_TEST_VALUE");
    failure(test, "unavailable");
    assert(KuBootstrapCliEnvStart());
    assert(!KuBootstrapCliEnvStart());
    failure(key("KU_TEST_MISSING"), "not_found");
    failure(key(""), "invalid_name");
    failure(key("KU_TEST_VALUE="), "invalid_name");
    static const uint8_t embedded[] = "KU_TEST_VALUE\0other";
    failure(ku_string_static(embedded, sizeof embedded - 1), "invalid_name");
    failure(ku_string_static((const uint8_t*)"\xff", 1), "invalid_name");
    uint8_t large[4097];
    memset(large, 'x', sizeof large);
    memcpy(large, "KU_TEST_", 8);
    failure(ku_string_static(large, sizeof large), "invalid_name");
    failure(ku_string_static(large, sizeof large - 1), "not_found");
    reject_allocations = 1;
    failure(test, "allocation_failed");
    reject_allocations = 0;
    success("KU_TEST_EMPTY", (const uint8_t*)"", 0);
    static const uint8_t expected[] = "test \xe4\xb8\xad\xe6\x96\x87\n=7";
    success("KU_TEST_VALUE", expected, sizeof expected - 1);
#if !defined(_WIN32)
    failure(key("KU_TEST_BAD"), "invalid_value");
    failure(key("KU_TEST_LONG"), "invalid_value");
    static uint8_t maximum[65536];
    memset(maximum, 'a', sizeof maximum);
    success("KU_TEST_MAX", maximum, sizeof maximum);
    pthread_t worker;
    assert(pthread_create(&worker, NULL, outside_entry, NULL) == 0);
    assert(pthread_join(worker, NULL) == 0);
    success("KU_TEST_VALUE", expected, sizeof expected - 1);
#endif
    return 0;
}
'''


def verify(args, root):
    for name, expected in [('c_cli_env.c', 'c0b07000ab0bbc498797be2bc6d45ff767b32d43b4e208946f10730a971f61d0'),
                           ('c_fs_common.c', '93a62d574878b7d2b5523a78028bf8f88cbfbaecda1260570e37b4659eaa2a12')]:
        src = args.backend / name
        if name == 'c_fs_common.c' and not src.exists():
            src = HERE / 'core/src/backend' / name
        data = src.read_bytes()
        if sha256(data).hexdigest() != expected:
            raise ValueError('provider input differs from production ' + name)
        (root / name).write_bytes(data)
    (root / 'cli_env.c').write_bytes((HERE / 'runtime/cli_env.c').read_bytes())
    source = root / 'test.c'
    source.write_text(HARNESS, encoding='utf-8')
    binary = root / ('test.exe' if os.name == 'nt' else 'test')
    flags = ['-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror']
    if args.sanitizers:
        flags += ['-fsanitize=address,undefined', '-fno-sanitize-recover=all']
    if os.name == 'posix':
        flags.append('-pthread')
    tool_env = {'PATH': '/usr/bin:/bin', 'HOME': str(root), 'TMPDIR': str(root), 'LC_ALL': 'C'}
    build = subprocess.run([args.cc, *flags, source, '-o', binary], cwd=root, stdin=subprocess.DEVNULL,
                           timeout=45, capture_output=True, env=tool_env)
    if build.returncode or build.stderr:
        raise ValueError(('C ABI harness failed to compile', build.returncode, build.stderr[:400]))
    synthetic = {'KU_TEST_VALUE': 'test 中文\n=7', 'KU_TEST_EMPTY': ''}
    if os.name == 'posix':
        synthetic.update(KU_TEST_BAD=b'\xff', KU_TEST_LONG=b'b' * 65537, KU_TEST_MAX=b'a' * 65536)
    run = subprocess.run([binary], cwd=root, stdin=subprocess.DEVNULL, capture_output=True,
                         timeout=20, env=synthetic)
    if run.returncode or run.stdout or run.stderr:
        raise AssertionError(('provider assertion failed', run.returncode))
    print('PASS cli.env answer ownership, allocation failure, startup, invalid names and bounds')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--backend', type=Path, default=HERE / 'runtime')
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitizers', action='store_true')
    parser.add_argument('--scratch', type=Path, default=Path('/tmp') if os.name == 'posix' else Path.cwd())
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku-test-env-', dir=args.scratch) as folder:
        verify(args, Path(folder).resolve())
