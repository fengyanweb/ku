# kit · 可选 Ku 源码包

使用 KU-DEV-02 的 CLI。将整个 kit 目录复制到有 ku.mod 的项目根目录，在项目根执行一次 `"$KU" i ./kit`，保留 ku.mod、ku.lock 和 kit 源码。缓存为空时先用 `"$KU" i --locked` 恢复本地依赖。没有导入的项目无需安装。

```ku
import { ParseInt } from "@kit/number"
import { SortInts, LowerBound } from "@kit/collection"
import { EqualInt } from "@kit/expect"

fn main(): null! {
    scores = SortInts([ParseInt("-4")?, 8, 3])
    EqualInt(LowerBound(scores, 3), 1, "first position of 3")?
    println(json.encode(scores)?)
    return ok(null)
}
```

可放入 src/main.ku，运行 `"$KU" run --locked` 应得到 `[-4,3,8]`。

| 导入路径 | 用法和边界 |
|---|---|
| @kit/number | ParseInt 接受 ASCII 十进制，可带正负号，拒绝空白和溢出。最多 65536 字节。Abs、Clamp、Isqrt 用 Result 报告错误，Isqrt 返回向下取整的平方根。Min、Max 直接返回整数。 |
| @kit/collection | SortInts 消费整数数组并稳定升序排列。LowerBound 读取有序数组，返回首个不小于键的下标或长度。IndexOf 查无结果返回 -1。Unique 对字符串按首次出现顺序去重。 |
| @kit/text | SplitChar 以一个 Unicode 标量分割，保留空字段。Join 接受字符串数组和分隔符。文本限 1000000 字节，分割最多 65536 项。 |
| @kit/csv | ReadCsv 返回 CsvRow 数组，每行 fields 是字符串数组。逗号分隔，双引号成对转义，支持带引号的换行，空行表示一个空字段，空输入得到零行。WriteCsv 输出 CRLF，拒绝零字段行。全表限制 65536 个字段及 1000000 字节。内存内处理，运行环境的预算仍有效。 |
| @kit/path | NormalizePath(path, windows) 只做词法规范化，Windows 用盘符绝对路径、UNC 共享或普通相对路径。WalkFiles(root) 从进程当前目录解析相对路径，按层返回普通文件的绝对路径。稳定目录树下跳过子项链接和特殊文件，最多 32 层、10000 项、1000000 路径字节。不能用作路径权限检查。 |
| @kit/expect | Require(condition, label)? 和 EqualInt(actual, expected, label)? 失败时返回带域、错误码和用例名的错误。测试入口返回 null!，请用 ? 传播。 |
| @kit/random | NextSeed(seed)? 以 1 到 2147483646 的显式种子生成下一项 MINSTD 值。仅用于可重放数据，不能生成密码、密钥或临时文件名。 |
