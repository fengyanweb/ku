# fileblock · 按记录分块读取文本

这是可选的本地 Ku 包。读入范围由 C 适配器限定，字段解析、数值转换和求和在 [scan.ku](tests/scan.ku) 内使用 Ku 完成。使用现有 C 互操作工具链和 [kit](../kit)，不改变 fs.read 或整份 CSV 报告的上限。

在包外新项目内复制本包的 ku.mod 和 src 到 fileblock 子目录，执行 `"$KU" i ./fileblock`。CSV 示例同样安装 kit。使用默认原生后端构建。移动可执行文件时保留同级 ku-runtime.d。

```ku
import { ReadBlock } from "@fileblock/read"
```

- `ReadBlock(path, offset, size, csv)?` 返回最多 65536 字节的完整记录。传入绝对路径、从 0 开始的字节位置、fs.size 得到的原始大小和 CSV 模式开关。每次用返回串的 byte_len 推进，offset 达到 size 时停止。
- lines 模式在 LF 后切分。CSV 模式从记录开头扫描，避开引号内换行与成对引号，在 LF、CRLF 或单 CR 后切分。块内的格式验证交给 ReadCsv，不能把任意文件偏移量当成记录起点。
- 适合稳定的 UTF-8 普通文件。单条记录含终止符不得超过一个块。拒绝 NUL、末级链接、非法 UTF-8、未找到边界的超长记录。每块打开和关闭一次文件，检查文件类型和长度。不会把同长度的并发改写识别为新版本。不要用于正在写入的文件。
- 扫描例子接受无标题的两列 CSV，第二列为十进制整数。输出记录数和第二列合计。lines 模式输出行数和零。

```sh
python3 -IB tests/verify.py "$KU"
```

测试在临时目录中完成两个本地包的安装和离线构建，搬移应用及依赖后读入超过 1 MB 的 UTF-8 文件，校验跨块 CRLF、多行引号、空文件、非文本与过长输入。

## 跨块 CSV 记录

使用 `import { ReadRecords } from "@fileblock/read"` 后可调用 `ReadRecords(path, offset, size)?`。该入口按完整 CSV 记录返回，普通块仍为最多 65536 字节。首条记录装不下时才扩展读取，单条记录连同终止符最多 262144 字节，扩展读取只返回一条记录。双引号、UTF-8 标量、CRLF 跨块时仍按整条记录交给后续解析器。空文件返回空串。调用方按结果的 byte_len 递增 offset。完整用法见 [csv-stream](../csv-report/stream/README.md)。
