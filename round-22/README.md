# Ku 第 22 轮技术报告

[直接读取本目录](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-22/README.md)

基线为第 21 轮整合提交 54686fc0eeaf，性能同时对照 ship20c、ship21d。本轮目标是恢复性能、减少跨语言手写声明并补齐运行时能力。最终产品 5ebd94aec332，macOS ARM64 候选 ship22f，CLI 6c7ee259ca49，SDK 组合身份 c8132f54268c，主库 fd5a3f4e3e80。此处仅发布研发报告。

| 报告 | 阅读范围 | 原文 |
|---|---|---|
| [ku-round22.md](ku-round22.md) | 六问全文。1 性能，2 声明和包装，3 陌生库，4 满载、内存与额度，5 跨入口差异，6 产品及安全边界 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-22/ku-round22.md) |
| [ku-round22-interop.md](ku-round22-interop.md) | 第 2、3、6 问的证据。90 项业务、21 份旧材料、6 个新库的首次结果与独立复验 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-22/ku-round22-interop.md) |
| [ku-round22-performance.md](ku-round22-performance.md) | 第 1、4 问的证据。交错计时、同版噪声、九程序、冷启动、满载失败窗和 Node 内存 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-22/ku-round22-performance.md) |
| [ku-round22-acceptance.md](ku-round22-acceptance.md) | 第 4、5、6 问的证据。并发与综合各 36 项、ABI、独立装配和各平台实测范围 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-22/ku-round22-acceptance.md) |

并发 36 项通过。综合自动核对 23 项通过、5 项失败、8 项待复核，结合补验后 25 项通过、11 项部分通过。原始失败仍列在收据列。实际改动包括共享任务与工作额度、复用泛型检查结果、对齐 TCP 错误、补齐 Redis 七项及保留未等待的外部对象。

建议优先核对九项 C 业务的生命周期约束、六库满载的两个不合格窗口和短 TCP、健康请求的不利样本。六语言业务含补验 81/90，陌生库首次 3/6，未达到全部接入或全面恢复性能的目标。Linux 与 Windows 尚无本轮目标系统安装实跑结果。
