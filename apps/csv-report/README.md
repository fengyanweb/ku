# csv-report · 本地 CSV 报告

使用 KU-DEV-05 开发版并保留同级 kit 和 stats。Ku 的 path 依赖要求包位于项目内，prepare.py 在本地生成私有 vendor 快照。重复执行会替换该脚本生成的目录，请勿把手工修改放进 vendor。源包和锁不一致会导致锁定安装失败。只有明确更新源码依赖时才重新执行 `"$KU" i` 并检查 ku.lock。

```sh
python3 -B prepare.py
"$KU" i --locked
"$KU" fmt --check
"$KU" check --offline --deny-unused
"$KU" test --locked
"$KU" build --release --locked -o .ku/csv-report
python3 -IB verify.py .ku/csv-report
```

生成的单文件程序可独立运行。Python 只用于准备本地依赖和独立校验。verify.py 使用 csv、json、statistics 和 math.fsum 核验稳定排序、分组、错误处理和拒绝覆盖文件，默认生成 15,000 行明细，另可传 `--rows 1500`。

```sh
.ku/csv-report samples/销售.csv --where 商品 苹果 --min 收入 0 --select 城市 --select 备注 --sort 收入 --desc
.ku/csv-report samples/销售.csv --value 收入 --group 城市 --sort mean --desc --format json
.ku/csv-report samples/销售.csv --value 收入 --format csv -o 统计.csv
```

第二条按平均收入从高到低输出北京、上海、西安。西安的观测为空，count 为 0，missing 为 1，sum 为 0，其余指标为空。

- 默认按原顺序输出明细，可重复指定 --select。列名区分大小写且原样匹配。--where 按文本相等筛选，--min 和 --max 指定数值列及包含边界的阈值。各条件取交集。先验证记录宽度，再按条件短路，仅解析参与计算的数值。
- --value 汇总单个数值列，可加 --group 按一列原始文本分组。默认按首次出现排序。聚合采用 [stats](../stats) 的总体统计，支持对 count、missing、sum、mean、min、max、median、p95、variance、stddev 排序。无分组且无记录时仍返回一个空汇总，有分组且无匹配时返回零组。
- 明细 --sort 按输入数值列稳定排序，允许排序列不在投影中。--desc 反转方向，空值始终排在最后。明细 JSON 保留字段原始字符串。数值列空白记为缺失，汇总不可得的指标在 JSON 中为 null、在 CSV 中为空字段。
- CSV 输入为 UTF-8，逗号分隔，首条为表头。引号内允许换行、逗号和转义双引号。空表头、重名、列数不符、引号错误和无效观测均终止导出。错误记录号从表头 1 开始。-o 按当前目录解析，只创建新文件，未给出时写标准输出。
- 内存内处理，输入和输出各不超过 1,000,000 字节，CSV 最多 65,536 个字段、1,024 列和 4,096 个分组。数值文本规则见 stats。导出的文本原样保留，包括可能被电子表格当作公式的字段。处理不可信输入时请按纯文本导入。

实现直接导入已有 @kit/csv 的 ReadCsv、WriteCsv，因此应用内无需第二份 CSV 状态机。汇总调用 @stats/stats 的 Describe，明细和分组都复用 Order。原本分别读取 7 项统计量的写法和共用一次排序的示例见 stats 文档。

## 大文件

需要处理超出整表限制的输入时可使用 [csv-stream](stream/README.md)。它沿用上面相同的列名、筛选、分组、排序和输出选项。完整报告按块进入 Ku，精确分位数和明细排序使用有界临时文件。原单文件 csv-report 的依赖、用法和上限保持不变。
