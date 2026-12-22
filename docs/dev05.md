# KU-DEV-05 本地开发工具

使用独立目录中的 ku 和同目录 SDK。公开版虽然同为 0.0.21，未包含这些扩展。以下命令在解压后的开发目录执行，不修改 PATH 或编辑器配置。

```sh
KU="$PWD/ku"
"$KU" doctor --backend runner --json
"$KU" create daily --template cli
(cd daily && "$KU" check && "$KU" run -- "你好 Ku" && "$KU" build --release)
./bin/subtool stats "apps/subtool/samples/采访 中文.srt"
./bin/csv-report "apps/csv-report/samples/销售.csv" --value 收入 --group 城市 --sort mean --desc --format json
./bin/file-organizer scan "apps/subtool/samples" --type srt
```

默认构建使用本机 C 工具链。Runner 需要 SDK 指定的 Rust 编译器。迁移工具链时保留整个目录，外库应用按其文档保留同级 ku-runtime.d。库代码放入使用方项目，首次用 `"$KU" i ./vendor/stats` 安装并保存清单和锁，换机器后用 `"$KU" i --locked` 恢复，之后可离线构建。不要用其他构建的 libku.rlib 替换本包文件。

## 文本、文件与数值

```ku
import { math } from "std"

fn main(): null! {
    row = "上海::10.5::"
    cols = row.split("::")
    amount = cols[1].parse_float()?
    println(cols.join(" | "))
    println(row.index_of("::"))
    println(math.sqrt(amount))
    return ok(null)
}
```

- str.len()、index_of() 和 slice 使用 Unicode 标量。找不到返回 -1，空查找串位置为 0。byte_len() 返回 UTF-8 字节数。组合重音和表情序列可能含多个标量。
- split 接受字面分隔串，保留首尾和连续空字段。空分隔串在标量之间分割，首尾各有空项。lines 处理 LF 和 CRLF，末尾换行后不追加空行。数组 join 预先计算字节总数，直接写入最终字符串。
- parse_int 返回 int!，只接受可选正负号和十进制 ASCII 数字，超出有符号 64 位范围报错。parse_float 返回 float!，输入不超过 65536 字节，不接受首尾空白、十六进制、NaN 或无穷值。需要对十进制位数和下溢施加限制时使用 [ParseDecimal](../apps/stats/src/decimal.ku)。不要用 float 保存需要精确计算的货币金额。
- fs.size 和 fs.modified_unix 接受只读路径，分别返回字节数和向下取整的 Unix 秒。目录、缺失目标和末级符号链接返回错误。两项元数据相等无法排除同秒、同长度的内容变化。
- std.math 包含 pi、e、abs、sqrt、exp、ln、log10、sin、cos、tan、asin、acos、atan、atan2、pow、hypot、min、max、floor、ceil、round、trunc、is_finite、is_nan。参数为 float。角度使用弧度，round 中点远离零。底层采用平台双精度运算，定义域外和溢出时先用 is_nan、is_finite 判定，跨平台比较使用与量级相称的容差。

## 减少重复处理

见 [原程序](../examples/dev05/before.ku)、[新程序](../examples/dev05/after.ku) 和 [逐项验证](../tests/support/dev05_examples.py)。以下对应同一份 TSV 工时报告的十个函数。始终保留列宽、时限、格式和缺失字段处理。

| 位置 | 之前 | 现在 |
|---|---|---|
| upload_bytes | fs.read(path)? 再取 byte_len | fs.size(path) |
| modified | 读取单独的 .mtime 文件，再按 JSON 转换 | fs.modified_unix(path) |
| row_count | 手写 lines 循环并处理最后一行 | text.lines().len() |
| columns | 手写 fields 扫描制表符 | line.split("\\t").len() |
| section_marker | clone、chars 和逐个比较两个冒号 | title.index_of("::") |
| minutes | json.decode 和 as_int | value.parse_int()?，保留规范格式校验 |
| labels | 手写 join_parts 逐个拼接 | kept.join(" / ") |
| unassigned | fields 和 join_parts 两段工具代码 | split 后用 ids.join(",") |
| net_minutes | 自行切分每行，再解析 JSON 整数 | split 后复用 minutes |
| display_title | 遍历字符并追踪最后一个分隔符 | title.split("::") 后取末项 |

## 可运行项目和边界

- [字幕](../apps/subtool/README.md) 支持八类原操作和搜索、统计、重叠检查。subtool-http 在回环地址提供转换等服务。
- [Tasks API](../apps/tasks-api/README.md) 使用本机 PostgreSQL 17。首次只在独立空库执行该项目的 001_schema.sql 并按说明授权。写入与幂等回执用一条 SQL 的隐式事务，连接严格重置。没有公网身份认证。移除临时库即可回退，其他项目无迁移。
- [CSV 报告](../apps/csv-report/README.md) 使用 [统计库](../apps/stats/README.md) 和 [kit](../apps/kit/README.md)，支持选择、分组、过滤、排序和导出。完整报告遵守解析器的字节与字段限制。分位点按 type 7 插值。总体方差与样本方差的最小样本量分别为 1 和 2。
- [文件整理器](../apps/file-organizer/README.md) 默认预览。只在可信且操作期间不会被其他进程写入的目录中使用。先处理命名冲突，显式传入 --apply 才执行变更。回滚失败需要核对列出的路径。
- [集合](../apps/collections/README.md) 同步借用回调可短路或传播错误。选择大对象时优先返回下标。需要独立值时显式 clone，泛型实例化到 int、float 或 bool 时按值复制。常量、只读借用和资源句柄仍受检查。可写的拥有型形参可以更新成员，不可直接重新绑定形参。
- [编码](../apps/codec/README.md) 提供 UTF-8 文本的 Base64、十六进制和百分号编码。使用 std.bytes 的程序需要显式按原生路径构建。
- CLI 的 check、run、IR 和 Runner 路径复用同一次入口解析结果。跨进程构建仍重新检查输入并调用 C 工具链。当前没有跳过外部头文件和工具链验证的二进制缓存。

## 设计参考

本轮核对了 [Python 统计接口](https://docs.python.org/3/library/statistics.html)、[Kotlin 集合顺序](https://kotlinlang.org/docs/collection-ordering.html)、[Rust 迭代器](https://doc.rust-lang.org/std/iter/trait.Iterator.html)、[Go 模块](https://go.dev/doc/modules/managing-dependencies)、[Swift 基础类型](https://docs.swift.org/swift-book/documentation/the-swift-programming-language/thebasics/)、[TypeScript 收窄](https://www.typescriptlang.org/docs/handbook/2/narrowing.html) 和 [Zig 语言参考](https://ziglang.org/documentation/master/)。接口沿用 Ku 的显式错误、同步只读借用和本地锁定依赖。

## 分块输入

对超过整表上限的稳定文本，参见 [fileblock](../apps/file-stream/README.md)。扫描示例只汇总无标题的两列数据。需要全表排序和分组时仍须遵守 csv-report 的输入上限。

## 文件更新与依赖恢复

已有文本需要追加或同目录原子替换时，可单独安装 [textsave](../apps/text-save/README.md)。已有文件用 AppendText 或 ReplaceText，新文件用 fs.write_new。只在单写入者维护的目录使用，追加失败先检查文件末尾。跨平台行为与权限限制见包文档。

`python3 -IB tests/support/dev05_install.py "$KU"` 在临时目录中创建和迁移项目，检查缓存损坏、锁冲突、源码变更、重命名和循环引用。测试只使用本地依赖。库目录变化后先确认要采用的内容，再执行 ku i 更新锁。

同一集合有重复键时，可用 [SortIndices](../apps/collections/README.md) 保持原有相对顺序。FilterIndices 的结果能直接交给 SortSubset。二者只排序位置。要取完整匹配项用 Find，需要区分空值与未命中时用 FindIndex。
