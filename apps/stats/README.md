# stats · Ku 双精度统计库

无外部依赖。使用支持 std.math 和 str.parse_float 的 KU-DEV-05 开发版。库的测试入口在 src/tests 中，执行以下命令会校验两个入口。生成的测试程序只用于本地验证。

```sh
"$KU" fmt --check
"$KU" check --locked --deny-unused src/tests/stats_test.ku
"$KU" check --locked --deny-unused src/tests/decimal_test.ku
"$KU" test --locked
python3 -IB verify.py "$KU"
"$KU" build --locked --release src/tests/stats_test.ku -o .ku/stats-test
.ku/stats-test
```

verify.py 在临时目录生成独立 path 消费项目，用 11 组向量和 Python 标准库核对样本、分位数、排序、范数及点积，同时比较解释器与原生程序的输出字节。

把 ku.mod 和 src 复制到调用方项目的 vendor/stats，执行 `"$KU" i ./vendor/stats`。实际消费方见 [csv-report](../csv-report)。所有统计、排序和向量 API 都借用输入并返回 Result。

```ku
import { Describe, Percentile, Dot } from "@stats/stats"
import { ParseDecimal } from "@stats/decimal"

fn main(): null! {
    v = [ParseDecimal("9.0")?, 1.0, 2.0, 4.0]
    summary = Describe(v, false)?
    println(summary.mean)
    println(Percentile(v, 75.0)?)
    println(Dot(v, v)?)
    return ok(null)
}
```

结果依次为 4、5.25 和 102。

| 函数 | 约定 |
|---|---|
| Sum、Mean、Extrema | Neumaier 补偿求和。空和为 0，平均数及极值拒绝空数组。Extrema 返回 min、max。 |
| Order(v, descending)、Median、Percentile(v, p) | 稳定归并排序返回下标，不改变原数组。分位点采用 type 7，在 (n−1)p/100 位置线性插值。p 取 0 到 100，允许小数。空数组没有分位数。 |
| Variance、StdDev、Describe | 第二个参数 false 表示总体，true 表示样本。先修正舍入后的均值，再缩放残差计算标准差。总体至少 1 项，样本至少 2 项。Describe 合并 count、sum、mean、min、max、median、p95、variance、stddev，两个分位点共用一次排序。 |
| Add、Scale、Dot、Norm | 逐元素相加、标量乘法、补偿点积、缩放后的二范数。两个向量必须等长。空向量点积、范数均为 0。 |
| ParseDecimal | 最多 128 UTF-8 字节，去除首尾空白后允许正负号、小数点、e/E 指数。至多 15 位有效数字，计入尾零，指数绝对值 ≤400。拒绝空值、非法字符、溢出及非零数下溢为 0。 |

用一个 `s = Describe(v, false)?` 可以替代分别调用 Sum、Mean、Extrema、Median、Percentile、Variance、StdDev 的 7 个调用点。以同一组指标计算时，排序次数从 2 次减为 1 次，均值和偏差也只算一次。调用方仍负责决定哪些观测缺失。

所有计算采用二进制浮点。十进制转换直接使用 parse_float，根号和有限值检测使用 std.math。加和、乘积或方差超出有限范围会返回错误，即使最后的平均值本可表示。极小方差可能下溢为零。需要精确十进制的账务计算请使用相应的定点表示。

## 接口迁移对照

在同一批应用测试下，以物理行数统计两个库文件，最初的 Ku 版本共 332 行。接入标准接口后为 255 行。decimal.ku 从 76 行减为 22 行，stats.ku 从 256 行减为 233 行。

| 任务 | 初版 Ku 实现 | 当前调用 |
|---|---|---|
| 判断有限值 | `x - x != 0.0` 拒绝非法值 | `!math.is_finite(x)` |
| 计算平方根 | 按四的幂缩放后循环 8 次牛顿迭代 | `math.sqrt(x)` |
| 转换十进制 | 手动逐位累积尾数、分段缩放指数 | `raw.parse_float()?`，另检查位数、指数与下溢 |
