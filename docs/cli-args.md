# 开发版命令行参数 / Development build arguments

本地开发版新增 `cli.args(): [str]!`。在同步入口读一次，按需把值传给后续任务。结果不含可执行文件名、Ku 选项或源文件名。没有参数时得到空数组。命令行文本须是有效 Unicode；不可表示的路径会报错。

Read `cli.args()` in synchronous setup, then pass the necessary values to tasks. The result contains only program arguments in order, or an empty array. Invalid text is rejected. This API belongs to this development build.

```ku
import { cli } from "std"

fn main(): null! {
    args = cli.args()?
    for value in args {
        println(value)
    }
    return ok(null)
}
```

下例中的 `ku` 指独立开发版可执行文件。将它替换为实际安装路径即可，无需修改 PATH。使用 `ku run` 时，第一个独立的 `--` 分隔工具与程序参数；`--locked` 或 `--offline` 等 Ku 选项放在它之前。编译后运行时不需要分隔符。

Use the installed development binary in place of `ku`. Only `ku run` consumes the first standalone `--`. Put Ku options before it. Native and Runner executables receive their arguments directly.

```sh
ku create showargs -t cli
cd showargs
ku run -- "采访 字幕.srt" --shift -1500
ku run src/main.ku -- "采访 字幕.srt" --shift -1500
ku build --release -o showargs
./showargs "采访 字幕.srt" --shift -1500
ku build --release --backend runner -o showargs-runner
./showargs-runner "采访 字幕.srt" --shift -1500
```

四次程序输出相同。All four invocations print the same three lines.

```text
采访 字幕.srt
--shift
-1500
```

`ku run -- "" -- --help` 会传入空字符串、`--` 和 `--help`，第一个参数对应首行空行。These are three separate values, including the empty first argument.
