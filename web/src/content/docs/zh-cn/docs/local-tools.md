---
title: '用 Ku 开发本地工具与异步服务'
description: '通过可运行的 Ku 示例处理命令行参数、JSON、集合、文件和异步任务。'
kuVersion: '0.0.22'
verifiedAt: '2026-12-22'
sources:
  - 'apps/devtools/README.md'
  - 'apps/stats'
  - 'apps/collections'
  - 'apps/subtool'
  - 'apps/tasks-api'
  - 'apps/csv-report'
  - 'apps/file-organizer'
---

以下示例使用 Ku 0.0.22 和配套 SDK。原生构建需要目标平台的 C 编译器。显式 Runner 还需要与 SDK 匹配的 Rust 工具链。

## 处理文本与数组

将下面的程序保存为 `strings.ku`。运行 `ku run strings.ku`，会依次得到 `订单` 和 `1 / 2 / 3`。

<!-- strings.ku -->

```ku
fn Identity<T>(x: T): T { return x }

fn label(value: str | int): str { return str(value) }

fn main() {
    title = Identity("  订 单  ").trim()
    println(title.split(" ").join(""))
    ids = [1, 2, 3]
    labels = ids.map(fn(id: int): str { return label(id) })
    println(labels.join(" / "))
}
```

编译器从实参推断 `Identity` 的类型参数。`label` 接受字符串或整数，不能传入布尔值。`map` 的回调返回字符串，因此结果可以直接 `join`。`split` 使用字面分隔符，保留空字段。`trim` 处理两端空白，保留中间空格。

## 读取文件与命令行参数

用 UTF-8 保存一个名为 `中文 样本.txt` 的文件，内容为“你好”后接一个 LF 换行。将程序保存为 `files.ku`，执行 `ku run files.ku -- "中文 样本.txt"`。文件占 7 字节，去掉换行后剩 2 个 Unicode 标量。组合字符或表情可能包含多个标量。

<!-- files.ku -->

```ku
import { cli, fs } from "std"

fn main(): null! {
    args = cli.args()?
    if (args.len() != 1) fail "expected one path"
    text = fs.read(args[0])?
    println(fs.size(args[0])?)
    println(text.trim().len())
    return ok(null)
}
```

用同步入口读取 `cli.args()?`，再将需要的参数传给任务。`--` 后的参数按顺序传入，列表不含程序名。`fs.read` 适合能整体放入内存的文本。`fs.write_new`、`fs.copy_new` 和 `fs.move_new` 会拒绝覆盖已有目标。

## 从标准输入读取 JSON

保存为 `orders.ku`，执行 `ku run orders.ku`。输入一行 `{"name":"  茶  "}` 并回车，程序输出 `茶`。

<!-- orders.ku -->

```ku
import json from "std.json"

fn main(): null! {
    line = input("")?
    order = json.decode(line)?
    name = order["name"]?.as_str()?
    println(name.trim())
    return ok(null)
}
```

`input("")` 读取一行，不显示提示。`json.decode` 解析文本，`as_str()` 检查字段类型。JSON 格式错误、缺少 `name` 或字段类型错误时，`?` 会传递错误。

## 异步返回值与错误

把程序保存为 `async.ku`，执行 `ku run async.ku`。输出为 `4.25`。

<!-- async.ku -->

```ku
async fn amount(raw: str): float! {
    parts = raw.trim().split(",")
    if (parts.len() != 2) fail "expected name,amount"
    return parts[1].trim().parse_float()
}

async fn main(): null! {
    price = (await amount("米, 4.25"))?
    println(price)
    return ok(null)
}
```

调用异步函数会返回一次性 Task。`await` 取回结果，随后 `?` 将失败传给调用方。字段数错误时程序会返回 `expected name,amount`。这里的输入只有两个普通字段，带引号或字段内换行的数据请使用下方的 CSV 工具。

## 本地包、统计与闭包

在空目录运行 `ku init`。把[Ku 源码](https://github.com/fengyanweb/ku/tree/v0.0.22/apps)中的 `apps/stats` 和 `apps/collections` 分别复制到项目的 `vendor/stats` 和 `vendor/collections`，保留其中的 `ku.mod` 和 `src`。依次执行 `ku i ./vendor/stats`、`ku i ./vendor/collections` 和 `ku i --locked`。将下面的代码保存为 `src/main.ku`，执行 `ku run --offline src/main.ku`。

<!-- statistics.ku -->

```ku
import { math } from "std"
import { Describe, Percentile } from "@stats/stats"
import { FilterIndices } from "@collections/array"

fn main(): null! {
    values = [9.0, 1.0, 2.0, 4.0]
    summary = Describe(values, false)?
    println(summary.mean)
    println(Percentile(values, 75.0)?)
    println(math.sqrt(6.25))
    threshold = 4.0
    keep = (&v: float): bool => v >= threshold
    println(json.encode(FilterIndices(values, keep))?)
    return ok(null)
}
```

输出依次为 `4`、`5.25`、`2.5`、`[0,3]`。`Describe(values, false)` 计算总体方差和标准差，传 `true` 则按样本计算，至少需要两个数。`Percentile` 的参数范围为 0 到 100。`FilterIndices` 返回从零开始的下标。回调捕获阈值，通过 `&v` 只读借用元素，原数组仍可用。

`std.math` 提供 `pi`、`sqrt`、`ln`、`pow`、`sin`、`cos`、`floor`、`ceil` 和 `round` 等函数，传入的数值须为 `float`。可用 `math.is_finite` 检查结果。点积、范数和百分位数由[统计源码包](https://github.com/fengyanweb/ku/tree/v0.0.22/apps/stats)提供。

## 检查、测试与构建

把下面的测试保存为 `normalization_test.ku`。运行 `ku fmt --check normalization_test.ku` 检查格式，不会写文件。运行 `ku test normalization_test.ku`，断言失败会让命令返回非零状态。

<!-- normalization_test.ku -->

```ku
fn main() {
    if ("  Ku  ".trim() != "Ku") panic("unexpected whitespace")
}
```

- 交付时保留 `ku.mod` 和 `ku.lock`。在新目录先恢复锁定依赖，之后可以离线检查、运行与构建。
- 在示例所在目录运行 `ku check strings.ku` 和 `ku build strings.ku -o demo`。在 macOS 上使用默认 Apple Command Line Tools 时，重复构建同一输出可在输入及现有产物通过校验后复用原生结果。修改工具链、参数或输出文件可能触发重新编译。若修改函数后生成的 C 发生变化，仍需重新编译整个 C 翻译单元。
- VS Code 中可用 `Ku: Show Version` 核对扩展实际使用的 CLI。编辑器能从泛型调用和已声明的回调结果补全成员。类型与所有权错误以 `ku check` 为准。

## 从源码运行字幕工具和流式 CSV 工具

以下示例从 Ku 0.0.22 源码根目录运行。macOS 需要 Python 3、Rust 和 C 工具链，先按 [CSV 工具说明](https://github.com/fengyanweb/ku/tree/v0.0.22/apps/csv-report/stream)准备本地依赖。

```sh
(cd apps/subtool && ku i --locked && ku build --release --locked -o subtool)
apps/subtool/subtool stats "apps/subtool/samples/采访 中文.srt"
python3 -IB apps/csv-report/stream/build.py "$(command -v ku)" "$PWD/apps/csv-report/stream/.ku/tools/csv-stream"
apps/csv-report/stream/.ku/tools/csv-stream apps/csv-report/samples/销售.csv --value 收入 --group 城市 --sort mean --desc --format json
```

字幕样本共 3 条，实际覆盖 4200 毫秒。销售报表按城市分组，北京的均值为 8.5，上海的中位数为 10.5，西安的空值不计入均值。工具按块读取 UTF-8 CSV，能处理跨块引号及字段内换行。精确分位数与排序使用临时文件。默认上限为每条输入 256 KiB、4096 个分组、临时数据合计 512 MiB。搬移程序时保留同级 `ku-runtime.d`。

在另外的临时目录里放一个名为 `样本` 的子目录，放入自建的 `.txt` 文件。按[文件整理工具说明](https://github.com/fengyanweb/ku/tree/v0.0.22/apps/file-organizer)从源码构建后，用可执行文件的绝对路径执行 `rename 样本 --type txt --prefix 已校对-`。默认只显示预览，先检查目标和冲突。

## 向本地子进程传入文本

下面的示例适用于 macOS 和 Linux。安装 Rust 和 C 工具链并准备好桥接库锁文件对应的 Cargo 依赖。在空目录运行 `ku init`，将 Ku 源码中的 `apps/devtools/process` 整个目录复制为 `./process`，再运行 `ku i ./process`。把下面的代码保存为 `src/main.ku`。

<!-- process.ku -->

```ku
import { RunInput } from "@localprocess/api"

fn main(): null! {
    answer = RunInput("/bin/cat", ["-"], "来自 Ku 的输入\n", 2000)?
    if (answer.status != 0) fail answer.stderr
    print(answer.stdout)
    return ok(null)
}
```

运行 `ku run src/main.ku`，输出 `来自 Ku 的输入`。`RunInput` 直接将参数传给可执行文件，通过标准输入发送 UTF-8 文本，最后一个参数是毫秒超时。这里通过 `status` 判断子进程是否成功。启动失败和超时由 `?` 传递。同步调用会阻塞当前线程，限用于可信的本地命令行程序。

## 异步数据库示例

[`apps/tasks-api`](https://github.com/fengyanweb/ku/tree/v0.0.22/apps/tasks-api) 展示异步 HTTP 与 PostgreSQL。创建请求用 `request_id` 去重，修改时传入当前 `version`。查询通过参数绑定传值。请按该项目的 README 使用临时私有数据库，服务只监听本机回环地址。
