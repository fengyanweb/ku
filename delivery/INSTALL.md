# Ku 0.0.21

把整个归档解压到独立目录。macOS、Linux 使用目录内的 `./ku`，Windows PowerShell 使用 `.\ku.exe`。
运行 `ku -v` 和 `ku doctor --backend runner --json` 核对版本及 SDK。保留 0.0.20 的完整目录，回退时选择原目录里的 CLI。
请保留 ku-runtime.json、ku-runtime-deps.json、libku.rlib、deps 和各 native 目录的相对位置。

`ku run main.ku` 直接运行。默认原生构建使用 `ku build --release main.ku -o app` 和匹配目标的 C 编译器。
显式 Runner 使用 `ku build --release --backend runner main.ku -o app`，需要对应主机 Rust 1.99.1 和系统链接器。Windows 输出名使用 app.exe。
MSVC 包使用 x64 MSVC ABI，GNU 包使用 x64 MinGW-w64 ABI；与开发工具链一致的用户选择对应包。
C、C++、Rust、Go、JavaScript 和 Python 使用各自的本地适配器及依赖。程序搬移须带上同级 ku-runtime.d。
Rust 需要与 Ku 主机 ABI 相匹配的工具链。Go 的 cgo 需要 C 编译器，Windows 的两个包都需 x64 MinGW-w64 GCC 用来构建 Go 桥接。
JavaScript 构建和运行需要同架构 Node.js 20+，Linux 构建此适配器需要 glibc 2.34+；每次调用产生一个独立的 Node 子进程。
数据库客户端按实际使用安装。native PG 构建按需设置 KU_PG_LIB；Runner 按需从 KU_PG_RUNTIME_DIR 加载匹配架构的 libpq。

Extract the entire archive into a fresh directory and run the bundled CLI. Select the matching MSVC or GNU toolchain on Windows.
Default Release builds use the native C backend. Explicit Runner builds need the exact host Rust 1.99.1 and a linker.
Ship a built application's ku-runtime.d alongside its executable. See docs/interop-rust-go-js.md for provider requirements.
Keep the old version in its own directory to roll back. Apache-2.0 and all dependency notices are included in LICENSE, NOTICE, THIRD_PARTY.json and THIRD_PARTY/.
