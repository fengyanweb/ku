---
title: Calling foreign libraries
description: 'Add a project-local adapter and ship the runtime files your application needs.'
kuVersion: '0.0.21'
verifiedAt: '2026-12-10'
sources:
  [
    'src/interop/mod.rs',
    'docs/interop-rust-go-js.md',
    'tests/acceptance/packages_interop.py',
  ]
slug: en/v0.0.21/docs/guide/foreign-libraries
---

Put a trusted library and its Ku adapter under your project, for example in `vendor/my_lib`. A source package provides `ku.mod`, `src/ku.interop` and a Ku module exporting its API. Install the local dependency and lock the build:

```sh
ku i ./vendor/my_lib
ku run --locked
ku build --release --locked -o app
```

| Library    | Adapter and runtime requirements                                                                                                                                                                                                                                                     |
| ---------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Rust       | Use `kind = "rust"` with a Cargo manifest, checked-in lockfile and C ABI bindings. Provide a `staticlib` and exported adapter functions. Cargo dependencies must be cached or vendored. The Rust host ABI must match Ku.                                                             |
| Go         | Use `kind = "go"`, a Go module, vendored third-party dependencies and cgo exports. Both Windows Ku packages require x64 MinGW-w64 GCC to build the Go bridge. Use `KU_INTEROP_GO_CC` for the path to `gcc.exe`.                                                                      |
| JavaScript | Use `kind = "javascript"` with a local ES module or synchronous CommonJS exports. Bundle relative module dependencies. Building and running need Node.js 20+ for the target architecture. Each call starts its own Node process; group related steps in one export when appropriate. |
| C / C++    | Declare headers and supported functions or class operations in the native descriptor. The declarations, target compiler, ABI and required libraries must agree.                                                                                                                      |
| Python     | Use the local module or supported wheel workflow with a compatible Python interpreter and explicit adapter.                                                                                                                                                                          |

**Building C ABI bindings.** Ku uses Clang to read the declarations in C headers for C, Rust and Go adapters. When the bridge compiler is GCC (including MinGW-w64 GCC), keep the `clang` executable on PATH as well. Clang is needed on the machine that builds the bridge. To run a prebuilt application elsewhere, copy its runtime files and supply any runtime required by the library.

Copy the generated `ku-runtime.d` beside the binary when moving the app. Leave its directory layout and notices intact. JavaScript passes strings, booleans, integers and null; large Ku integers use BigInt. Exceptions are returned through Ku's Result. On Linux the JavaScript adapter requires glibc 2.34 or newer.

[Rust, Go and JavaScript adapter examples](https://github.com/fengyanweb/ku/blob/v0.0.21/docs/interop-rust-go-js.md)
