# subtool · 本地字幕工具

请用同目录开发版 Ku。公开 0.0.21 尚无 `std.cli` 与安全落盘接口。两个成品可单文件搬移，运行时不需要 Ku、Node、FFmpeg、数据库或网络服务。源码的两个入口都导入 `core` 里的同一份 Ku 包。

## 从源码构建

在本目录下使用指向开发版的绝对路径 `$KU`。首次从本地 `path:core` 按锁恢复，无需下载依赖。空缓存时不能直接用 `--offline`。

```sh
"$KU" i --locked
"$KU" check --offline
"$KU" test --locked
"$KU" fmt --check
"$KU" run --offline -- check "samples/采访 中文.srt"
"$KU" build --release --locked -o subtool
"$KU" build --release --locked src/server.ku -o subtool-http
```

## 使用

在空的输出目录执行，第二次运行时请换一个输出名。所有相对路径都从当前工作目录计算。

```sh
./subtool check "samples/采访 中文.srt"
./subtool search "samples/采访 中文.srt" "Ku"
./subtool stats "samples/采访 中文.srt"
./subtool conflicts "samples/采访 中文.srt"
./subtool shift "samples/采访 中文.srt" --time -1500 -o early.srt
./subtool convert early.srt --to vtt -o early.vtt
./subtool split "samples/采访 中文.srt" --at 00:01:00.000 --out-dir parts
./subtool merge parts/left.srt parts/right.srt --offset 60000 -o full.srt
./subtool bilingual "samples/采访 中文.srt" samples/translation.srt -o bilingual.srt
./subtool extract bilingual.srt -o text.txt
./subtool batch convert samples --to vtt --out-dir output-dir
```

下面三个只读命令向标准输出写报告，不需要指定输出文件。有效输入即使没有匹配或存在重叠也返回 0。参数错误、文件错误或解析失败时返回非零。

- `search` 在字幕正文中按字面量区分大小写查找。每条命中只输出一次，保留原时间和多行正文，序号为从 1 开始的输入顺序。关键词不能为空或全为空白。
- `stats` 报告字幕条数、正文行数、正文字符数（Unicode 标量，含空格，不含换行）、首条起点到最后结束的跨度及有字幕的总毫秒数。重叠区间只累计一次。示例的跨度是 61300 毫秒，有字幕的时间为 4200 毫秒。
- `conflicts` 与 `stats` 的 `overlaps` 均按开始时间稳定排序，统计与此前字幕重叠的后续条数。首尾相接不算重叠。每条冲突列出一条结束最晚的先前字幕、当前字幕及重叠区间。最多显示 50 条明细，总数不截断。

示例偏移后移除第一条，剩余两条为 0–1500 和 58400–60000 毫秒。切分时，第三条跨越切点，左段 59900–60000，右段从 0 到 1500。合并按起点稳定排序，不把切开的两条自动粘回一条。双语要求起止逐条相同。负偏移跨过零点时截断起点，整条在零以前则移除。

仅处理普通 UTF-8 文本字幕。支持 BOM、混合换行、WebVTT 标识和定位的同格式保留。跨格式遇到无法保证无损的标识、设置、标记或实体时明确拒绝。WebVTT 正文中的空格行在同格式处理时原样保留，转 SRT 时会明确拒绝。含行内时间戳的字幕不支持改变时间轴。NOTE、STYLE、REGION 和头元数据不进入转换。时间使用有符号 64 位整数毫秒。文件读写每份最多 1,000,000 字节，输入最多 65,536 行。

输入请选择普通文件。输出父目录应存在，split 和 batch 可创建最后一层目录。使用同目录临时文件与硬链接提交，已有目标、别名或不支持硬链接的文件系统会报错。切分在提交前检查两个目标，第二个提交失败时回滚本次第一个文件。两个文件不构成断电事务。批处理只处理目录直接子项，先固定排序，再转换另一种扩展名，保留成功项，遇到失败以非零状态结束。

## 本机服务

```sh
./subtool-http --port 8765
```

另开终端验证，完成后在服务终端按 Ctrl+C。

```sh
curl -fsS http://127.0.0.1:8765/health
curl -fsS --data-binary @"samples/采访 中文.srt" 'http://127.0.0.1:8765/convert?to=vtt'
curl -fsS --data-binary @"samples/采访 中文.srt" 'http://127.0.0.1:8765/shift?time=-1500'
```

服务固定绑定回环。请求体直接放 UTF-8 字幕，最多 262,144 字节。转换结果以文本返回。非法字幕或缺少选项返回 400，服务端根据 Content-Length 提前拒绝超限请求并返回 413。若客户端在收到响应前坚持发送超大正文，可能先看到写入断连。接口不打开请求指定的文件、不下载 URL、不执行命令。
