"""Exercise the Windows Node companion before the installed SDK build."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from uuid import uuid4


HOST = r"""
#define WIN32_LEAN_AND_MEAN
#define KU_INTEROP_HOST
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <wchar.h>
#include "ku_interop_abi.h"

typedef int (*Call)(const char *, const KuInteropValue *, size_t, KuInteropValue *);
typedef void (*Release)(KuInteropValue *);

int main(void) {
    wchar_t path[32768];
    DWORD size = GetModuleFileNameW(NULL, path, 32768);
    if (!size || size >= 32768) return 2;
    wchar_t *separator = wcsrchr(path, L'\\');
    const wchar_t leaf[] = L"ku_bridge.dll";
    if (!separator || separator - path + sizeof(leaf) / sizeof(*leaf) >= 32768) return 2;
    memcpy(separator + 1, leaf, sizeof(leaf));
    HMODULE dll = LoadLibraryExW(path, NULL,
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    if (!dll) {
        fprintf(stderr, "could not load companion (Windows status %lu)\n", (unsigned long)GetLastError());
        return 2;
    }
    Call call = (Call)(void *)GetProcAddress(dll, "ku_interop_call_v1");
    Release release = (Release)(void *)GetProcAddress(dll, "ku_interop_free_v1");
    if (!call || !release) return 2;
    const uint8_t text[] = {'x', 0, 0xe9, 0x9b, 0xaa};
    KuInteropValue input = {KU_INTEROP_STR, 0, 0, text, sizeof(text)};
    KuInteropValue result = {0};
    int status = call("echo", &input, 1, &result);
    int correct = !status && result.tag == KU_INTEROP_STR && result.length == sizeof(text) &&
                  !memcmp(result.data, text, sizeof(text));
    if (status && result.tag == KU_INTEROP_STR && result.length && result.length < 256)
        fprintf(stderr, "%.*s\n", (int)result.length, (const char *)result.data);
    release(&result);
    FreeLibrary(dll);
    if (!correct) return 1;
    puts("Windows JavaScript companion smoke passed");
    return 0;
}
"""

MODULE = """\
import { writeSync } from 'node:fs';
export function echo(value) {
    if (!process.env.SystemRoot || process.env.KU_JS_SMOKE_PRIVATE !== undefined)
        throw new Error('unexpected JavaScript companion environment');
    console.log('library output is private');
    writeSync(1, 'direct standard output is also private');
    return value;
}
"""


def probe_node_entry(node, install, cwd, root):
    pipe = "\\\\.\\pipe\\ku-js-" + uuid4().hex
    worker = str(install / "javascript_worker.mjs")
    module = str(install / "modules" / "main.mjs")
    for label, prefix in (("ordinary", ""), ("verbatim", "\\\\?\\")):
        result = subprocess.run(
            [node, prefix + worker, prefix + module, "echo", pipe],
            cwd=cwd, env={"SystemRoot": root}, stdin=subprocess.DEVNULL,
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            timeout=10, creationflags=subprocess.CREATE_NO_WINDOW,
        )
        # The worker returns 73 when it starts and encounters the absent pipe.
        print(f"Node entry {label} exit {result.returncode}", flush=True)
        if result.returncode != 73 and result.stderr:
            print(result.stderr[:2048], flush=True)


def capture_child_startup(build, install, bridge_command, executable, environment):
    # Recompile a disposable test copy with a separate startup stderr handle.
    # Keep CreateProcessW arguments, pipe, job, and launch environment identical.
    path = build / "javascript_windows.h"
    header = path.read_text(encoding="utf-8")
    replacements = (
        ("startup.StartupInfo.hStdError = silence;", r"""
    HANDLE captured = CreateFileW(L"node-startup.log", GENERIC_WRITE,
        FILE_SHARE_READ | FILE_SHARE_WRITE, &inherit, CREATE_ALWAYS, 0, NULL);
    if (captured == INVALID_HANDLE_VALUE) { CloseHandle(silence); return false; }
    HANDLE captured_handles[] = {silence, captured};
    startup.StartupInfo.hStdError = captured;
"""),
        ("&silence, sizeof(silence), NULL, NULL)",
         "captured_handles, sizeof(captured_handles), NULL, NULL)"),
        ("free(startup.lpAttributeList);", "free(startup.lpAttributeList);\n    CloseHandle(captured);"),
    )
    for before, after in replacements:
        if header.count(before) != 1:
            raise AssertionError("Windows Node startup fixture could not isolate stderr")
        header = header.replace(before, after)
    path.write_text(header, encoding="utf-8")
    subprocess.run(bridge_command, cwd=build, check=True, timeout=30)
    (build / "ku_bridge.dll").replace(install / "ku_bridge.dll")
    result = subprocess.run([executable], cwd=build, env=environment,
                            capture_output=True, text=True, check=False, timeout=10)
    print(f"Node companion capture host exit {result.returncode}", flush=True)
    if result.stderr:
        print(result.stderr[:2048], flush=True)
    captured = build / "node-startup.log"
    if captured.is_file():
        with captured.open("rb") as stream:
            print(stream.read(8192).decode("utf-8", errors="replace"), flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--node", required=True, type=Path)
    args = parser.parse_args()
    if os.name != "nt":
        raise SystemExit("Windows only")
    source = Path(__file__).resolve().parents[2] / "src" / "interop"
    compiler = os.environ.get("KU_INTEROP_CC") or os.environ.get("CC") or "clang"
    target = subprocess.check_output([compiler, "-dumpmachine"], text=True, timeout=15).strip()
    gnu = target.endswith(("-windows-gnu", "-mingw32", "-mingw64"))
    with tempfile.TemporaryDirectory(prefix="ku-js-bridge-") as scratch:
        build = Path(scratch)
        files = ("javascript_bridge.c", "javascript_windows.h", "javascript_worker.mjs")
        for name in files:
            shutil.copyfile(source / name, build / name)
        shutil.copyfile(source / "abi.h", build / "ku_interop_abi.h")
        (build / "host.c").write_text(HOST, encoding="utf-8")
        flags = ["-std=c11", "-O2"]
        portable = ["-static", "-static-libgcc"] if gnu else []
        bridge_command = [
            compiler, *flags, "-shared", *portable, '-DKU_JS_MODULE="modules/main.mjs"',
            "javascript_bridge.c", "-o", "ku_bridge.dll", "-lbcrypt",
        ]
        subprocess.run(bridge_command, cwd=build, check=True, timeout=30)
        subprocess.run(
            [compiler, *flags, *portable, "host.c", "-o", "host.exe"],
            cwd=build, check=True, timeout=30,
        )
        install = build / "detached 雪 companion"
        modules = install / "modules"
        modules.mkdir(parents=True)
        (modules / "main.mjs").write_text(MODULE, encoding="utf-8")
        for name in ("host.exe", "ku_bridge.dll", "javascript_worker.mjs"):
            (build / name).rename(install / name)
        environment = dict(os.environ, KU_INTEROP_NODE=str(args.node.resolve(strict=True)),
                           KU_JS_SMOKE_PRIVATE="isolated fixture value")
        probe_node_entry(environment["KU_INTEROP_NODE"], install.resolve(), build,
                         os.environ["SystemRoot"])
        # Ku's interpreted loader can hand LoadLibraryExW a verbatim Unicode path.
        executable = "\\\\?\\" + str(install.resolve() / "host.exe")
        result = subprocess.run([executable], cwd=build, env=environment,
                                capture_output=True, text=True, check=False, timeout=10)
        if result.returncode or result.stdout.strip() != "Windows JavaScript companion smoke passed":
            capture_child_startup(build, install, bridge_command, executable, environment)
            raise SystemExit(result.stderr or "unexpected Windows JavaScript companion smoke result")
        print(result.stdout.strip())


if __name__ == "__main__":
    main()
