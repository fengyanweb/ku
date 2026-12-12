"""Run local Rust, Go and JavaScript packages with an installed CLI and SDK."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import tempfile

from packages_interop import init, run, windows_dll_imports, write


INPUT = "a雪🙂"
MAX_INT = 9223372036854775807
DIGEST = hashlib.sha256(INPUT.encode("utf-8")).hexdigest()
EXPECTED = f"3\n3\n{DIGEST}\n{MAX_INT}\ntrue\ncall_error\n{DIGEST}\n"


def package(project, name):
    root = project / "vendor" / name
    write(root / "ku.mod", f'name = "{name}"\nversion = "0.1.0"\nroot = "src"\ninterop.version = "1"\n')
    return root / "src"


def native_package(project, kind, manifest):
    source = package(project, f"{kind}_text")
    write(source / "ku.interop", f'kind = "{kind}"\nmanifest = "{manifest}"\nnative = "bindings.interop"\n')
    write(source / "bindings.interop", """kind = "native"
language = "c"
module = "api"
header = "text.h"
export.Count = "count_utf8"
buffer.Count = "0:1"
""")
    write(source / "text.h", "#include <stdint.h>\nint64_t count_utf8(const uint8_t *text, int64_t size);\n")
    write(source / "api.ku", """fn Count(&data: str, size: int): int! {
    return __ku_interop_int("self", "Count", data, size)
}
""")
    return source


def rust_package(project):
    source = native_package(project, "rust", "rust/Cargo.toml")
    write(source / "rust/Cargo.toml", """[package]
name = "ku-interoperable-text"
version = "0.1.0"
edition = "2021"

[lib]
crate-type = ["staticlib"]
""")
    write(source / "rust/Cargo.lock", """version = 4

[[package]]
name = "ku-interoperable-text"
version = "0.1.0"
""")
    write(source / "rust/src/lib.rs", """/// The caller provides a readable buffer of exactly size bytes.
#[no_mangle]
pub unsafe extern "C" fn count_utf8(text: *const u8, size: i64) -> i64 {
    if size == 0 {
        return 0;
    }
    if size < 0 || text.is_null() {
        return -1;
    }
    let bytes = unsafe { std::slice::from_raw_parts(text, size as usize) };
    std::str::from_utf8(bytes).map_or(-1, |text| text.chars().count() as i64)
}
""")


def go_package(project):
    source = native_package(project, "go", "go/go.mod")
    write(source / "go/go.mod", "module example.org/ku/interoperable-text\n\ngo 1.23.0\n")
    write(source / "go/main.go", """package main

// #include <stdint.h>
import "C"

import (
    "unicode/utf8"
    "unsafe"
)

//export count_utf8
func count_utf8(text *C.uint8_t, size C.int64_t) C.int64_t {
    if size == 0 {
        return 0
    }
    if size < 0 || text == nil {
        return -1
    }
    bytes := unsafe.Slice((*byte)(unsafe.Pointer(text)), int(size))
    if !utf8.Valid(bytes) {
        return -1
    }
    return C.int64_t(utf8.RuneCount(bytes))
}

func main() {}
""")


def javascript_package(project):
    source = package(project, "js_hash")
    write(source / "ku.interop", 'kind = "javascript"\nmodule = "hash.mjs"\n')
    write(source / "helpers.mjs", """import { createHash } from "node:crypto";
export function hash(text) {
    return createHash("sha256").update(text, "utf8").digest("hex");
}
""")
    write(source / "hash.mjs", """import { writeSync } from "node:fs";
import { hash } from "./helpers.mjs";

export function sha256(text) {
    console.log("provider log must not escape");
    writeSync(1, "provider fd 1 must not escape\\n");
    return hash(text);
}

export function echoInt(value) { return value; }
export function echoBool(value) { return value; }
export function explode() { throw new Error("deliberate provider exception"); }
export function spin() { for (;;) {} }
""")
    write(source / "api.ku", """fn Sha256(&text: str): str! {
    return __ku_interop_str("self", "sha256", text)
}

fn EchoInt(value: int): int! {
    return __ku_interop_int("self", "echoInt", value)
}

fn EchoBool(value: bool): bool! {
    return __ku_interop_bool("self", "echoBool", value)
}

fn Explode(): int! {
    return __ku_interop_int("self", "explode")
}

fn Spin(): int! {
    return __ku_interop_int("self", "spin")
}
""")


def prepare(ku, project, env):
    init(ku, project, f"""import {{ Count as RustCount }} from "@rust_text/api"
import {{ Count as GoCount }} from "@go_text/api"
import {{ Sha256, EchoInt, EchoBool, Explode }} from "@js_hash/api"

fn main(): null! {{
    value = "{INPUT}"
    println(RustCount(value, {len(INPUT.encode("utf-8"))})?)
    println(GoCount(value, {len(INPUT.encode("utf-8"))})?)
    println(Sha256(value)?)
    println(EchoInt({MAX_INT})?)
    println(EchoBool(true)?)
    try {{
        println(Explode()?)
        fail("JavaScript throw returned normally")
    }} catch (err) {{
        println(err.code)
    }}
    println(Sha256(value)?)
    return ok(null)
}}
""")
    rust_package(project)
    go_package(project)
    javascript_package(project)
    install_errors = []
    for dependency in ("rust_text", "go_text", "js_hash"):
        try:
            stdout, _ = run([ku, "i", f"./vendor/{dependency}"], project, env)
            assert f"@{dependency}/api" in stdout, stdout
        except AssertionError as error:
            install_errors.append(f"{dependency}: {error}")
    if install_errors:
        raise AssertionError("\n".join(install_errors))
    lock = (project / "ku.lock").read_bytes()
    run([ku, "i", "--offline"], project, env)
    run([ku, "check", "--offline"], project, env)
    assert (project / "ku.lock").read_bytes() == lock


def assert_timeout_and_recovery(ku, project, env):
    write(project / "src/timeout.ku", f"""import {{ Sha256, Spin }} from "@js_hash/api"

fn main(): null! {{
    try {{
        println(Spin()?)
        fail("JavaScript spin returned normally")
    }} catch (err) {{
        println(err.code)
        println(err.message)
    }}
    println(Sha256("{INPUT}")?)
    return ok(null)
}}
""")
    actual, _ = run([ku, "run", "--offline", "src/timeout.ku"], project, env)
    assert actual == f"call_error\nJavaScript interop call timed out\n{DIGEST}\n", (actual, DIGEST)
    print("JavaScript worker timeout and next-call recovery passed")


def assert_delivery(ku, project, deploy, env, node, target):
    suffix = ".exe" if os.name == "nt" else ""
    native = deploy / f"native{suffix}"
    runner = deploy / f"runner{suffix}"
    native_out, _ = run([ku, "build", "--release", "--offline", "-o", native], project, env)
    assert "native c ok:" in native_out, native_out
    runner_out, _ = run([ku, "build", "--release", "--offline", "--backend", "runner", "-o", runner], project, env)
    assert "build ok:" in runner_out and "native c ok:" not in runner_out, runner_out

    interop = deploy / "ku-runtime.d" / "interop"
    companions = [child for child in interop.iterdir()
                  if child.is_dir() and child.name != "toolchain-notices"]
    assert len(companions) == 3, companions
    assert all((child / ".ku-bridge-identity").is_file() for child in companions), companions
    if target == "x86_64-pc-windows-gnu":
        assert (interop / "toolchain-notices" / "windows-gnu.txt").is_file(), interop
    assert sum(1 for child in companions if (child / "modules" / "hash.mjs").is_file()) == 1

    moved = deploy.with_name("moved 雪 delivery")
    deploy.rename(moved)
    project.rename(project.with_name("former source"))
    # Go and Rust build tools and the SDK are absent from lookup during
    # execution. JavaScript loads the explicitly selected Node runtime.
    detached = {name: os.environ[name] for name in ("SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR")
                if name in os.environ}
    detached.update(PATH=os.defpath, KU_INTEROP_NODE=str(node))
    for executable in (native, runner):
        try:
            actual, _ = run([moved / executable.name], moved, detached)
        except AssertionError as error:
            if os.name == "nt":
                for binary in (moved / executable.name, *moved.glob("ku-runtime.d/interop/*/*.dll")):
                    imports = windows_dll_imports(binary)
                    if imports:
                        error.add_note(f"{binary.name}\n" + "\n".join(imports))
            raise
        assert actual == EXPECTED, (actual, EXPECTED)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ku", type=Path, required=True)
    parser.add_argument("--node", type=Path, required=True)
    parser.add_argument("--target", required=True)
    parser.add_argument("--commit", required=True)
    arguments = parser.parse_args()
    ku = arguments.ku.resolve(strict=True)
    node = arguments.node.resolve(strict=True)
    env = os.environ.copy()
    env.update(KU_INTEROP_NODE=str(node), CARGO_NET_OFFLINE="true")
    with tempfile.TemporaryDirectory(prefix="ku-foreign-", dir=os.getenv("RUNNER_TEMP")) as scratch:
        root = Path(scratch)
        status = json.loads(run([ku, "doctor", "--backend", "runner", "--json"], root, env)[0])
        assert status["ready"] and status["installation_mode"] == "release-bundle", status
        assert status["source_commit"] == status["runtime_source_commit"] == arguments.commit, status
        assert status["runtime_target"] == arguments.target, status
        assert Path(status["installation_root"]).samefile(ku.parent), status
        project = root / "source"
        prepare(ku, project, env)
        assert run([ku, "run", "--offline"], project, env)[0] == EXPECTED
        if os.name == "nt":
            assert_timeout_and_recovery(ku, project, env)
        assert_delivery(ku, project, root / "delivery", env, node, arguments.target)
    print(json.dumps({
        "commit": arguments.commit,
        "target": arguments.target,
        "runtime_bundle": status["bundle_id"],
        "engines": ["interpreter", "moved native", "moved Runner"],
        "providers": ["Rust std", "Go unicode/utf8", "Node crypto and sibling module"],
        "detached_unicode_path": True,
    }))


if __name__ == "__main__":
    main()
