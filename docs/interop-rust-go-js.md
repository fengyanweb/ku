# 在 Ku 中调用 Rust、Go 和 JavaScript 库

将可信的库源码和适配器放进项目，例如 `vendor/my_lib`。库包需要 `ku.mod`、`src/ku.interop` 和一个普通的 Ku 导入模块。应用保持原来的安装、导入和构建方式。

```sh
ku i ./vendor/my_lib
ku run --locked
ku build --backend c --release --locked -o app
./app
```

也可以显式构建 Runner。分发构建好的程序时，将旁边的 `ku-runtime.d` 一起搬移。新接入目前用于项目自身和项目内的本地依赖。

下面三个例子各自放进一个名为 `my_lib` 的库包。三个例子共用同一份 `ku.mod` 和应用调用方式。

```toml
name = "my_lib"
version = "0.1.0"
root = "src"
interop.version = "1"
```

应用入口可以写成：

```ku
import { Twice } from "@my_lib/api"

fn main(): null! {
    println(Twice(21)?)
    return ok(null)
}
```

### Rust

`src/ku.interop` 指向相对于 `src` 的 Cargo 清单和 C 绑定说明。

```toml
kind = "rust"
manifest = "rust/Cargo.toml"
native = "bindings.interop"
```

`src/rust/Cargo.toml` 声明一个静态库。用 `cargo generate-lockfile --offline` 在这个 Cargo 包中生成并保留 `Cargo.lock`。

```toml
[package]
name = "my_rust_lib"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["staticlib"]
```

`src/rust/src/lib.rs` 导出具有 C 调用约定的适配函数。可以在适配函数内调用已有 crate 的实现。

```rust
#[unsafe(no_mangle)]
pub extern "C" fn twice(value: i64) -> i64 {
    value.wrapping_mul(2)
}
```

Ku 通过 Cargo 构建锁定的 Release 静态库。Cargo 依赖需已缓存或随源码提供。可以用 `KU_INTEROP_CARGO`、`KU_INTEROP_RUSTC` 选择工具。

### Go

用以下内容作为 `src/ku.interop`。

```toml
kind = "go"
manifest = "go/go.mod"
native = "bindings.interop"
```

在 `src/go` 中用 `go mod init example.com/my_lib` 建立模块，并创建 `main.go`。有第三方依赖时，准备模块的 `vendor` 后再交给 Ku。

```go
package main

// #include <stdint.h>
import "C"

//export twice
func twice(value C.int64_t) C.int64_t {
    return value * 2
}

func main() {}
```

Ku 使用 cgo 构建静态库。可以用 `KU_INTEROP_GO` 选择 Go 工具链。Windows 上两种 Ku 工具链都使用 x64 MinGW-w64 GCC 来构建 Go 桥接 DLL。可以用 `KU_INTEROP_GO_CC` 指定 `gcc.exe` 的绝对路径。它独立于 MSVC 版 Ku 构建应用程序时使用的 C 工具链。

### Rust 和 Go 共用的绑定文件

`src/bindings.interop` 使用现有 C 描述格式。

```toml
kind = "native"
language = "c"
module = "api"
header = "api.h"
export.Twice = "twice"
```

`src/api.h`：

```c
#include <stdint.h>
int64_t twice(int64_t value);
```

`src/api.ku`：

```ku
fn Twice(value: int): int! {
    return __ku_interop_int("self", "Twice", value)
}
```

Ku 为当前主机生成并缓存桥接库。适配函数应匹配声明的类型与所有权，Rust panic 与 Go panic 也应在外库一侧处理。

### JavaScript

用以下内容作为 `src/ku.interop`。

```toml
kind = "javascript"
module = "library.mjs"
```

`src/library.mjs`：

```js
export function twice(value) {
    return typeof value === "bigint" ? value * 2n : value * 2;
}
```

`src/api.ku`：

```ku
fn Twice(value: int): int! {
    return __ku_interop_int("self", "twice", value)
}
```

构建和运行需要匹配系统架构的 Node.js 20 或更高版本。若 `PATH` 上有多个 Node，可以给 `KU_INTEROP_NODE` 指定 `node` 或 `node.exe` 的绝对路径。也支持同步的 CommonJS 导出。模块依赖可以放进包内，用相对路径导入。每次调用有独立的 Node 进程和有界的输入、输出与等待时间。适合将多步 JavaScript 工作放进一个导出函数中执行。

JavaScript 接收和返回 `str`、`bool`、`int`、`null`。超出安全整数范围的 Ku 整数以 `BigInt` 传入，返回整数必须能装入 Ku 的有符号 64 位整数。JavaScript 抛出的异常通过 Ku 的 Result 返回。

Rust、Go 和 JavaScript 接入面向 macOS ARM64、Linux GNU x64、Windows MSVC x64 和 Windows GNU x64 的 Ku 安装。Rust 桥接的编译器应与安装版 Ku 的主机 ABI 一致。JavaScript 在 Linux 上要求 glibc 2.34 或更新版本。外库适配器沿用现有同步调用合同。
