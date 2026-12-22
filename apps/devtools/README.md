# 可选本地进程包

这是独立的开发样例。字幕软件和普通 Ku 项目都不依赖此包。只在可信的本地命令行程序中调用，不能把它暴露给 HTTP 客户端。

在本目录执行，先将 `KU` 指向开发版 Ku 的绝对路径。自建子程序使用开发版的 `cli.args()?`。Rust 桥接需要匹配本机的 Rust/C 工具链以及 `process/src/rust/Cargo.lock` 中已经缓存的依赖。可先用 `cargo metadata --locked --offline --manifest-path process/src/rust/Cargo.toml --format-version 1 > /dev/null` 检查缓存。

```sh
"$KU" i --locked
"$KU" build --release --locked src/child.ku -o child
"$KU" build --release --locked -o parent
KU_DEV_CHILD="$PWD/child" KU_DEV_TEXT='本地 示例😀' ./parent
```

输出应包含 `exit=0` 和 `stdout=["本地 示例😀","","a b","--"]`。搬移 parent 时保留同级 `ku-runtime.d` 并重新指定 child 的绝对路径。

在另一个 Ku 项目中使用时，把本目录下的 `process` 整个复制进项目，运行 `"$KU" i ./process`，然后按需导入接口。例如，下面的程序把一段文字写入本地命令的标准输入，读取输出并检查退出码。

```ku
import { RunInput } from "@localprocess/api"

fn main(): null! {
    answer = RunInput("/bin/cat", ["-"], "来自 Ku 的输入\n", 2000)?
    if (answer.status != 0) fail answer.stderr
    print(answer.stdout)
    return ok(null)
}
```

- `Env(name)?` 只读指定变量。缺失、非 UTF-8、超过 65,536 字节时返回错误，空值返回空字符串。
- `Run(absolute_path, args, timeout_ms)?` 直接提交参数数组，不经 shell，子进程的标准输入立即读到 EOF。返回 `status`、`stdout` 和 `stderr`。子程序非零退出码是正常结果。启动失败、信号中止、输出非 UTF-8、输出超限或超时均返回错误。
- `RunInput(absolute_path, args, stdin, timeout_ms)?` 使用相同的参数和返回值约定。它通过 Unix 域套接字将 UTF-8 文本原样送到子进程的标准输入，不追加换行，发送完毕即关闭输入。空字符串表示立即发送 EOF。输入单独限制为 65,536 字节，不支持 NUL。子进程提前关闭输入时，仍返回其实际退出码和输出，成功返回不保证它读完全部输入。
- 参数最多 128 个，内容合计最多 65,536 字节，不支持 NUL。stdout 和 stderr 合计最多 65,536 字节。超时设置为 1–30,000 毫秒。同步调用期间父程序等待，子进程启动调用本身受操作系统调度。
- 子进程使用独立进程组和空环境，继承当前目录。输入发送和标准输出、错误输出的读取共用一次调用的超时。正常结束或失败时清理该组并回收直接子进程。这不是沙箱，不限制文件访问、内存或 CPU，不支持脱离进程组的后台任务。
- 进程执行依赖 Unix 进程组，已在 macOS ARM64 实跑。非 Unix 平台明确返回不支持，未进行 Windows 安装验证。
