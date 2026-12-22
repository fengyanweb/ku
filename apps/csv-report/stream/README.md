# csv-stream

这是 [csv-report](../README.md) 的可选分块版本，使用相同的列选项和统计规则。输入必须是稳定的本地 UTF-8 普通文件。使用安装包中的完整目录，不要单独拷贝可执行文件。

```sh
# 从完整开发包根目录执行
./bin/stream/csv-stream apps/csv-report/samples/销售.csv --value 收入 --group 城市 --sort mean --desc --format json
```

从源码构建时，把 KU 指向已安装的开发版 ku 绝对路径。在 apps/csv-report/stream 内执行以下命令。需要本机 C 编译器。首次构建请选择不存在的输出文件。脚本在临时项目内组合本地包和上一级的 options.ku，核对锁文件、格式和类型，并离线构建。运行时只需程序及同级 ku-runtime.d。

```sh
python3 -IB build.py "$KU" "$PWD/.ku/tools/csv-stream"
.ku/tools/csv-stream ../samples/销售.csv --value 收入 --group 城市 --format csv -o 结果.csv
.ku/tools/csv-stream ../samples/销售.csv --select 城市 --select 商品 --sort 收入 --desc --format json
python3 -IB verify.py .ku/tools/csv-stream --cases edges stable cancel 10000x17
```

## 资源与结果

- 读取使用 fileblock。普通批次最多 64 KiB，跨块时单条记录含换行最多 256 KiB，不接受 NUL。CSV 的引号、转义、字段内换行、宽度校验沿用 kit。每批最多 65536 字段，每条最多 1024 列。只在文件起始处剥离一个 UTF-8 BOM。
- 计数、空值、总和、平均值、极值可在首次读取后得到。每组保留常数个数值，标签按第一次出现的顺序保存。最多 4096 组，标签总量最多 8 MiB。数值转换沿用 stats 的 ParseDecimal。缺失值不进入数值计算。
- 完整报告需要额外空间。Ku 先用补偿求和计算平均值，再以输入次序回放两遍投影后的数字，校正平均值舍入误差并缩放残差计算总体标准差和方差。中位数和 P95 使用完整分组内数值排序，在零基秩 (n−1)p/100 处做线性插值，不使用近似分位数。空组指标行为同 csv-report。
- 明细排序与分位数共用按需加载的 tape 本地 C 适配器。每批最多 65536 条或 4 MiB 数据，排序后以归并堆逐批返回。相同数值按输入顺序排列，缺失值始终在末尾。最多 96 个临时排序段。未排序明细直接分条写到输出暂存文件。
- 解析与统计都由 Ku 实现。每次仅编码当前记录。输出暂存、排序段和回放数据合计不超过 512 MiB，单条输出最多 1000000 字节。发布到新文件时还需额外一份结果大小的磁盘空间。所有检查完成后才按块发送到标准输出或发布新文件，不能覆盖已有文件。
- 处理中可用 Ctrl+C 取消。临时排序和回放使用匿名或关闭即删的文件。POSIX 最终输出在同一可信目录内暂存，以硬链接发布，文件系统需要支持硬链接。Windows 路径需使用本地盘符。不要在其他程序同时修改输入或输出目录时运行。无法保证断电、不可捕获取消或文件系统故障期间的清理。

## 核验

`verify.py` 不指定 --cases 时会依次验证边界、稳定排序、取消、1 万、10 万、100 万、200 万行。100 万行分别用 17 和 1024 组。可追加 `--classic /absolute/path/csv-report` 在小表上比较原工具的完整 CSV 和 JSON 字节。测试使用临时目录。每个数据集使用独立的精确整数频数表核对 ID、计数、缺失值和八项数值。时间包含命令启动和文件输出，不包括生成数据与独立核验。macOS 通过 /usr/bin/time -l 读取被测进程的最大 RSS。
