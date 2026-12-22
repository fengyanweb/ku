---
title: 接入其他语言的库
description: '声明项目内的适配器，构建应用并随程序分发所需的运行文件。'
kuVersion: '0.0.21'
verifiedAt: '2026-12-10'
sources:
  [
    'src/interop/mod.rs',
    'docs/interop-rust-go-js.md',
    'tests/acceptance/packages_interop.py',
  ]
slug: zh-cn/v0.0.21/docs/guide/foreign-libraries
---

将可信的外库和 Ku 适配器放到项目目录内，例如 `vendor/my_lib`。源码包提供 `ku.mod`、`src/ku.interop` 描述和导出 API 的普通 Ku 模块。安装本地依赖后锁定构建：

```sh
ku i ./vendor/my_lib
ku run --locked
ku build --release --locked -o app
```

| 外库       | 适配器和运行条件                                                                                                                                                                                |
| ---------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Rust       | 在 `kind = "rust"` 中指定 Cargo 清单、锁文件和 C ABI 绑定。库提供 `staticlib` 和可导出的适配函数。Cargo 依赖需已缓存或随项目提供，Rust 主机 ABI 要与 Ku 匹配。                                  |
| Go         | 使用 `kind = "go"`、Go 模块与 cgo 导出，第三方依赖随 `vendor` 提供。Windows 的 MSVC、GNU 两种 Ku 均使用 x64 MinGW-w64 GCC 构建 Go 桥接 DLL，可用 `KU_INTEROP_GO_CC` 指定 `gcc.exe` 的绝对路径。 |
| JavaScript | 用 `kind = "javascript"` 指定本地 ES 模块或同步 CommonJS 导出，相对模块依赖随包提供。构建与运行都需要目标架构的 Node.js 20+。每次调用启动独立 Node 进程，适合将相关操作放在一次导出调用里。     |
| C / C++    | 在原生描述中声明头文件、支持的函数或类操作，确认声明、目标编译器、ABI 及所需库匹配。                                                                                                            |
| Python     | 使用本地模块或受支持的 wheel 安装流程，准备兼容的 Python 解释器及显式适配层。                                                                                                                   |

**构建 C ABI 绑定。** Ku 使用 Clang 读取 C、Rust 和 Go 适配器的 C 头文件声明。如果桥接编译器是 GCC（包括 MinGW-w64 GCC），还需要让构建环境通过 PATH 找到 `clang`。Clang 只在构建桥接库时使用。把已构建的应用搬到另一台机器时，随应用提供运行文件，并准备该外库需要的运行环境。

搬移外库程序时，将生成的 `ku-runtime.d` 保留在可执行文件旁，并保留目录结构及许可证。JavaScript 可传递字符串、布尔值、整数和 null；较大的 Ku 整数通过 BigInt 传递，异常通过 Ku Result 返回。Linux 上的 JavaScript 适配器需要 glibc 2.34 或更高版本。

[Rust、Go 和 JavaScript 完整适配示例](https://github.com/fengyanweb/ku/blob/v0.0.21/docs/interop-rust-go-js.md)
