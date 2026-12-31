# Ku 第二十轮技术报告

[返回历轮目录](../README.md) · [本页 Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-20/README.md)

本轮要解决的核心问题是同一业务能否在两种执行入口保留相同的语言行为，并在受控资源内完成。先看综合与并发两张矩阵，再对照具体实现、失败样本与测量口径。

| 身份 | 记录 |
|---|---|
| 上轮 | 产品 26fdc02aa6a3，研发 1d49695d8235，CLI 1add96c86578，SDK faf9fb8db237 |
| 本轮 | 产品 4dca816e8814，工具与测试 126ae2d1393b，最终研发 d232e0c171aa |
| 本机工具链 | ship20c，CLI f7d5bf59b23e，SDK 44292db1841b，库 e03bc99693bf |
| 原综合口径 | 25 通过，11 部分通过 |
| 原并发口径 | 35 通过，1 失败 |

重点变化是公共服务等待计划、符合条件的状态存储复用、受管宿主结束、普通路由移交、原生布局和动态接收者。历史六语言 72 项中双端业务 65 项，严格普通调用 52 项。新增独立 18 项首次普通入口 9 项，继续修复后同题 11 项。允许必要声明与包装时该组 18 项均有双端结果。两个口径没有合并。

已通过的部分包括原语言用例、实际网络等待、数据库恢复、隔离宿主与工具链切换。并发 C22 首个报价耗时 2005.886 ms、返回 504，十窗 9/10。历史原样输入仍有三例不通过。公共语义、回调及外部 ABI 尚未收齐，短 TCP、编辑后构建和首次装载仍有不利观测。独立运行时 SDK 重建与完整融合装配分开验收。异平台安装实跑缺口见工具链报告。

## 阅读顺序

| 主题 | 涵盖内容 | GitHub | 原文 |
|---|---|---|---|
| 总览 | 本轮目标、实际结果及剩余限制 | [ku-round20.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-20/ku-round20.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-20/ku-round20.md) |
| 架构 | 公共语义、状态机、删除范围和维护成本 | [ku-round20-architecture.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-20/ku-round20-architecture.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-20/ku-round20-architecture.md) |
| 互操作 | 历史 72 项与独立 18 项、第一次尝试及复验 | [ku-round20-interop.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-20/ku-round20-interop.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-20/ku-round20-interop.md) |
| 生命周期 | 调用方、外部引用、宿主关闭和强制退出 | [ku-round20-lifecycle.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-20/ku-round20-lifecycle.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-20/ku-round20-lifecycle.md) |
| 网络 | 普通路由接管、预读与 TLS、健康请求和 TCP | [ku-round20-network.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-20/ku-round20-network.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-20/ku-round20-network.md) |
| 性能 | 构建、Task、冻结程序、4 MiB 往返与冷订单 | [ku-round20-performance.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-20/ku-round20-performance.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-20/ku-round20-performance.md) |
| 工具链 | 输入与重建、ABI、平台、诊断及编辑器 | [ku-round20-toolchain.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-20/ku-round20-toolchain.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-20/ku-round20-toolchain.md) |
| 综合验收 | R01–36、原门槛与本轮设计解释 | [ku-round20-acceptance.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-20/ku-round20-acceptance.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-20/ku-round20-acceptance.md) |
| 并发验收 | C01–36、冷单、取消、预算和附加验证 | [ku-round20-concurrency.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-20/ku-round20-concurrency.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-20/ku-round20-concurrency.md) |
| 问题及回答 | Q01–60 逐题回答 | [ku-round20-questions.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-20/ku-round20-questions.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-20/ku-round20-questions.md) |

## 技术问题

| 主题 | 阅读位置 |
|---|---|
| 公共语义 | [Q01](ku-round20-questions.md#q01) · [Q02](ku-round20-questions.md#q02) · [Q03](ku-round20-questions.md#q03) · [Q04](ku-round20-questions.md#q04) · [Q05](ku-round20-questions.md#q05) · [Q06](ku-round20-questions.md#q06) · [Q07](ku-round20-questions.md#q07) · [Q08](ku-round20-questions.md#q08) · [Q09](ku-round20-questions.md#q09) · [Q10](ku-round20-questions.md#q10) |
| 六语言入口 | [Q11](ku-round20-questions.md#q11) · [Q12](ku-round20-questions.md#q12) · [Q13](ku-round20-questions.md#q13) · [Q14](ku-round20-questions.md#q14) · [Q15](ku-round20-questions.md#q15) |
| 动态成员和原生对象 | [Q16](ku-round20-questions.md#q16) · [Q17](ku-round20-questions.md#q17) · [Q18](ku-round20-questions.md#q18) · [Q19](ku-round20-questions.md#q19) · [Q20](ku-round20-questions.md#q20) · [Q21](ku-round20-questions.md#q21) · [Q22](ku-round20-questions.md#q22) · [Q23](ku-round20-questions.md#q23) · [Q24](ku-round20-questions.md#q24) · [Q25](ku-round20-questions.md#q25) · [Q26](ku-round20-questions.md#q26) · [Q27](ku-round20-questions.md#q27) |
| 未等待及错误 | [Q28](ku-round20-questions.md#q28) · [Q29](ku-round20-questions.md#q29) · [Q30](ku-round20-questions.md#q30) · [Q31](ku-round20-questions.md#q31) · [Q32](ku-round20-questions.md#q32) · [Q33](ku-round20-questions.md#q33) · [Q34](ku-round20-questions.md#q34) |
| 退出和资源 | [Q35](ku-round20-questions.md#q35) · [Q36](ku-round20-questions.md#q36) · [Q37](ku-round20-questions.md#q37) · [Q38](ku-round20-questions.md#q38) · [Q39](ku-round20-questions.md#q39) · [Q40](ku-round20-questions.md#q40) · [Q41](ku-round20-questions.md#q41) · [Q42](ku-round20-questions.md#q42) · [Q43](ku-round20-questions.md#q43) |
| 网络及并发 | [Q44](ku-round20-questions.md#q44) · [Q45](ku-round20-questions.md#q45) · [Q46](ku-round20-questions.md#q46) · [Q47](ku-round20-questions.md#q47) · [Q48](ku-round20-questions.md#q48) · [Q49](ku-round20-questions.md#q49) · [Q50](ku-round20-questions.md#q50) |
| 性能、交付与实际限制 | [Q51](ku-round20-questions.md#q51) · [Q52](ku-round20-questions.md#q52) · [Q53](ku-round20-questions.md#q53) · [Q54](ku-round20-questions.md#q54) · [Q55](ku-round20-questions.md#q55) · [Q56](ku-round20-questions.md#q56) · [Q57](ku-round20-questions.md#q57) · [Q58](ku-round20-questions.md#q58) · [Q59](ku-round20-questions.md#q59) · [Q60](ku-round20-questions.md#q60) |

## 建议进一步复核

请优先评估三个取舍。服务、普通函数和独立任务怎样共用存活区间与异常边。第三方已开始的工作怎样在接收者离开后继续记账。合并桥接库时，怎样兼顾冷装载、独立宿主回收以及未使用模块零初始化。
