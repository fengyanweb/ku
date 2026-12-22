#!/usr/bin/env python3
"""One native executable exercising the linked fs providers, outside project sources."""

import argparse
from pathlib import Path
import os
import shutil
import subprocess
import tempfile


CALLER = r'''
#include <assert.h>
#include <stdlib.h>
#include <string.h>
#include "fs_read.h"
typedef struct { uint8_t *ptr; size_t len; size_t capacity; uint8_t storage; } KuProjectionString;
typedef struct { KuProjectionString domain, code, message; } KuBootstrapError;
typedef struct { bool ok; uint8_t value; KuBootstrapError error; } KuBootstrapResultNull;
extern KuBootstrapResultNull KuBootstrapFsWrite(const KuProjectionString *, const KuProjectionString *);
extern KuBootstrapResultNull KuBootstrapFsMkdir(const KuProjectionString *);
extern KuBootstrapResultNull KuBootstrapFsWriteNew(const KuProjectionString *, const KuProjectionString *);
extern KuBootstrapResultNull KuBootstrapFsWritePair(const KuProjectionString *, const KuProjectionString *,
                                                 const KuProjectionString *, const KuProjectionString *);
#define TEXT(s) ((KuProjectionString){ (uint8_t *)(s), sizeof(s) - 1u, 0, 0 })

static void expect_error(KuBootstrapResultNull result, const char *code) {
    KuBootstrapError e = result.error;
    assert(!result.ok && result.value == 0 && e.message.len);
    assert(!e.domain.storage && !e.code.storage && !e.message.storage);
    assert(e.domain.len == 2 && !memcmp(e.domain.ptr, "fs", 2));
    assert(e.code.len == strlen(code) && !memcmp(e.code.ptr, code, e.code.len));
}

static void read_back(KuProjectionString path, KuProjectionString text) {
    KuString arg = {path.ptr, path.len, path.capacity, path.storage};
    KuResult_str result = KuBootstrapFsRead(&arg);
    assert(result.ok && result.value.len == text.len);
    assert(!text.len || !memcmp(result.value.ptr, text.ptr, text.len));
    if (result.value.storage == KU_STRING_OWNED) free(result.value.ptr);
}

static void check_publish(KuProjectionString absolute, KuProjectionString text) {
    KuProjectionString path = TEXT("测试 文件夹/新文件.txt");
    KuProjectionString first = TEXT("测试 文件夹/左.srt");
    KuProjectionString second = TEXT("测试 文件夹/右.srt");
    KuProjectionString rolled_back = TEXT("测试 文件夹/重复.txt");
    KuProjectionString other = TEXT("第二行\n");
    KuProjectionString empty = TEXT("");
    KuProjectionString invalid = TEXT("\xff");
    KuProjectionString nul = TEXT("测试 文件夹/截断\0bad");
    KuProjectionString missing = TEXT("无目录/文件");
    static uint8_t large[1000001];
    KuProjectionString oversize = {large, sizeof(large), 0, 0};
    KuProjectionString long_path = {large, 32769, 0, 0};
    memset(large, 'a', sizeof(large));

    expect_error(KuBootstrapFsWriteNew(&nul, &text), "publish_failed");
    expect_error(KuBootstrapFsWriteNew(&empty, &text), "publish_failed");
    expect_error(KuBootstrapFsWriteNew(&invalid, &text), "publish_failed");
    expect_error(KuBootstrapFsWriteNew(&long_path, &text), "publish_failed");
    expect_error(KuBootstrapFsWriteNew(&path, &invalid), "publish_failed");
    expect_error(KuBootstrapFsWriteNew(&path, &oversize), "publish_failed");
#ifndef _WIN32
    KuProjectionString symlink_path = TEXT("悬空链接");
    expect_error(KuBootstrapFsWriteNew(&symlink_path, &text), "publish_failed");
#endif
    assert(KuBootstrapFsWriteNew(&path, &text).ok);
    expect_error(KuBootstrapFsWriteNew(&path, &other), "publish_failed");
    read_back(path, text);
    assert(KuBootstrapFsWriteNew(&absolute, &empty).ok);
    read_back(absolute, empty);

    // Pre-existing destinations on either side must not be overwritten.
    expect_error(KuBootstrapFsWritePair(&path, &other, &second, &text), "publish_failed");
    expect_error(KuBootstrapFsWritePair(&first, &other, &path, &other), "publish_failed");
    read_back(path, text);
    expect_error(KuBootstrapFsWritePair(&first, &text, &second, &invalid), "publish_failed");
    expect_error(KuBootstrapFsWritePair(&first, &text, &missing, &other), "publish_failed");

    // Both initial probes see a missing file. The second link must collide
    // with the first; successful retry proves rollback removed that link.
    KuBootstrapResultNull conflict = KuBootstrapFsWritePair(&rolled_back, &text, &rolled_back, &other);
    expect_error(conflict, "publish_failed");
    KuProjectionString reason = TEXT("output conflict or hard links unavailable");
    assert(conflict.error.message.len == reason.len &&
           !memcmp(conflict.error.message.ptr, reason.ptr, reason.len));
    assert(KuBootstrapFsWriteNew(&rolled_back, &other).ok);
    read_back(rolled_back, other);

    assert(KuBootstrapFsWritePair(&first, &text, &second, &other).ok);
    read_back(first, text);
    read_back(second, other);
}

int main(int argc, char **argv) {
    assert(argc == 3);
    KuProjectionString dir = TEXT("测试 文件夹");
    KuProjectionString path = TEXT("测试 文件夹/输出.txt");
    KuProjectionString absolute = {(uint8_t *)argv[1], strlen(argv[1]), 0, 0};
    KuProjectionString text = TEXT("第一行\nA\0B\n");
    KuProjectionString empty = TEXT("");
    KuProjectionString invalid = TEXT("\xff");
    KuProjectionString nul = TEXT("测试 文件夹/输出.txt\0bad");
    static uint8_t large[1000001];
    KuProjectionString oversize = {large, sizeof(large), 0, 0};
    assert(KuBootstrapFsMkdir(&dir).ok);
    assert(KuBootstrapFsMkdir(&dir).ok);
    assert(KuBootstrapFsWrite(&path, &text).ok);
    expect_error(KuBootstrapFsMkdir(&path), "mkdir_failed");
    expect_error(KuBootstrapFsMkdir(&empty), "mkdir_failed");
    expect_error(KuBootstrapFsMkdir(&nul), "mkdir_failed");
    expect_error(KuBootstrapFsWrite(&dir, &text), "write_failed");
    expect_error(KuBootstrapFsWrite(&nul, &empty), "write_failed");
    expect_error(KuBootstrapFsWrite(&path, &invalid), "write_failed");
    expect_error(KuBootstrapFsWrite(&path, &oversize), "content_too_large");
    read_back(path, text);
    assert(KuBootstrapFsWrite(&path, &empty).ok);
    read_back(path, empty);
    assert(KuBootstrapFsWrite(&absolute, &text).ok);
    read_back(absolute, text);
    KuProjectionString publish_path = {(uint8_t *)argv[2], strlen(argv[2]), 0, 0};
    check_publish(publish_path, text);
    return 0;
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", type=Path, required=True)
    parser.add_argument("--runtime", type=Path, required=True)
    parser.add_argument("--cc", default=os.getenv("CC", "clang"))
    parser.add_argument("--sanitizers", action="store_true")
    parser.add_argument("--cwd", action="store_true", help="use emit-c working-directory paths")
    args = parser.parse_args()
    backend = args.core.resolve() / "src/backend"
    driver = args.core.resolve() / "bootstrap/tools/compiler_driver"
    runtime = args.runtime.resolve()
    with tempfile.TemporaryDirectory(prefix="ku-fs-") as directory:
        root = Path(directory).resolve()
        binding = root / "c_fs_current_directory.c"
        if not args.cwd:
            binding.write_bytes(b'''#if defined(__APPLE__)
#include <mach-o/dyld.h>
#endif
#if !defined(_WIN32)
#include <unistd.h>
#endif
static KuString ku_fs_base_locator(void) {
    return ku_string_static((const uint8_t *)"../src", 6);
}
''' + (runtime / "relative_fs.h").read_bytes())
        sources = [root / "caller.c"]
        sources[0].write_text(CALLER, encoding="utf-8")
        # Separate translation units mirror the link-plan provider ABI.
        for name, source, arity in [
                ("Read", driver / "fs_read.c", 1),
                ("Mkdir", runtime / "fs_mkdir.c", 1),
                ("Write", runtime / "fs_write.c", 2),
                ("WriteNew", runtime / "fs_write_new.c", 2),
                ("WritePair", runtime / "fs_write_pair.c", 4)]:
            result, value = ("KuResult_str", "KuString") if name == "Read" else (
                "KuBootstrapResultNull", "KuProjectionString")
            signature = ", ".join([f"const {value} *"] * arity)
            unit = root / (name + ".c")
            prefix = '' if args.cwd else (
                '#if defined(__linux__)\n#define _POSIX_C_SOURCE 200809L\n#define _XOPEN_SOURCE 700\n#endif\n')
            unit.write_text(
                prefix
                + source.read_text(encoding="utf-8")
                + f'\ntypedef {result} (*expected)({signature});\n'
                + f'_Static_assert(_Generic(&KuBootstrapFs{name}, expected: 1, default: 0), "ABI");\n',
                encoding="utf-8")
            sources.append(unit)
        build = root / "build"
        (build / "src").mkdir(parents=True)
        (build / "bin").mkdir()
        flags = ["-std=c11", "-O2", "-pedantic-errors", "-Wall", "-Wextra", "-Werror"]
        if args.sanitizers:
            flags.extend(["-fsanitize=address,undefined", "-fno-sanitize-recover=all"])
        binary = "test.exe" if os.name == "nt" else "test"
        subprocess.run([args.cc, *flags, "-I", root, "-I", runtime, "-I", driver, "-I", backend,
                        *sources, "-o", build / "bin" / binary], cwd=root, check=True, timeout=30)
        moved = root / "moved project"
        shutil.move(build, moved)
        absolute = root / "absolute.txt"
        published = root / "published.txt"
        base = root if args.cwd else moved / "src"
        other_base = moved / "src" if args.cwd else root
        if os.name != "nt":
            (base / "悬空链接").symlink_to("missing.txt")
        subprocess.run([moved / "bin" / binary, absolute, published], cwd=root, check=True, timeout=10)
        if os.name != "nt" and (os.readlink(base / "悬空链接") != "missing.txt" or (base / "missing.txt").exists()):
            raise RuntimeError("publish replaced or followed a dangling link")
        if any(root.rglob(".ku-*")) or (base / "测试 文件夹/截断").exists():
            raise RuntimeError("publish leaked a temporary or truncated a NUL path")
        folder = base / "测试 文件夹"
        if (published.read_bytes() or (folder / "左.srt").read_bytes() != "第一行\nA\0B\n".encode()
                or (folder / "右.srt").read_bytes() != "第二行\n".encode()):
            raise RuntimeError("incorrect publication contents")
        if ((other_base / "测试 文件夹").exists() or (folder / "输出.txt").read_bytes()
                or absolute.read_bytes() != "第一行\nA\0B\n".encode()):
            raise RuntimeError("incorrect output bytes or base after relocation")
    print("PASS fs.read, mkdir, write, write_new, write_pair, rollback, contents, errors, signatures",
          "working-directory" if args.cwd else "relocated")


if __name__ == "__main__":
    main()
