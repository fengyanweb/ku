# Ku 第十七轮技术报告

本轮检查同一段 Ku 程序在解释器与 LLVM 中的行为，减少网络操作的重复定义，核查等待、取消和资源归还，并验证六种语言的第三方库接入。性能对照沿用既有资源上限。

**验收未全部通过。** 综合矩阵 25 项通过、11 项部分通过。并发矩阵 35 项通过、1 项失败。两张表有交叉，分别计数。建议先读[总报告](ku-round17.md)，再对照[性能实测](ku-round17-performance.md)和[冷首单失败](ku-round17-order.md)。

[回到总目录](../README.md) · [本页 Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/README.md) · [总目录 Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/README.md)

## 版本和测量范围

| 对照 | 产品提交 | 研发提交 | CLI 摘要 | SDK bundle | libku.rlib |
|---|---|---|---|---|---|
| 第十六轮 ship16d | `a1c43b2cf1a8` | `5dc533b9a4f2` | `0c47fcc24397` | `89df860b8ec1` | `70250aa11988` |
| 第十七轮 ship17d | `cff96052ff4f` | `2c0ae897ed0f` | `66758767eac8` | `87e6197bf100` | `94755be04bf0` |

本轮 18 个固定运行时对象的汇总摘要为 `ca164fcd72e9`。本机为 Apple M1、8 GiB、macOS ARM64，Darwin 25.5.0。研发套件保留 0.0.22 版本号，默认 LLVM。各篇的 A、B、C、D 指不同快照，不能跨快照拼接成绩。短窗口实测限于文中条件。

## 主要变化和风险

- **已验证**　16 种网络操作的映射集中到公共声明。独立驱动串行测试中 101 次逻辑帧分配对应 3 次实际分配、3 次释放和 98 次复用。独立异步 PostgreSQL 订单验证从 9/12 恢复到 12/12。TLS 的大记录处理与连接回收有独立复验。
- **性能对照**　混合服务中短 TCP 每请求 CPU 从 381.006 降至 352.554 µs，系统调用从 63.52 降至 42.55，上下文切换从 11.27 降至 8.39。同服务健康请求 P99 从 0.800 升至 2.035 ms。小程序修改后构建从 20.257 升至 21.381 ms。九项迁移程序三入口均通过，旧输入仍为 6/9。不能据此断定所有执行路径性能相同。
- **部分完成**　IR 尚未覆盖全部 Task 降级，解释器和 LLVM 的部分等待队列、恢复载体仍然独立。HTTP 移交仅限解释器的同步专用监听器。历史库 18/18 包含 12 项自动、3 项选模块、3 项补声明。陌生库 14/18 包含 10 项自动、2 项选模块、2 项补声明。Axios 业务、对象生命周期和取消详见[实库报告](ku-round17-interop.md#axios)。
- **失败**　C22 在全新副本的两秒截止内未能稳定完成六库首单。一次带跟踪实测为 2004.523 ms、HTTP 504，关闭跟踪后也复现。未重放结果未知的订单。另有四个陌生目标未通过，分别涉及 tinyexpr 的可写输出指针、tinyobjloader 的嵌套对象链、itoa 的泛型实例方法，以及 XlsxWriter 固定版本撤回。
- **未验证**　Linux GNU 和 Windows GNU 仅完成交叉链接，Windows MSVC 仅生成目标文件。WASM 在 Node 上测试。隔离编辑器宿主有 B 的通过记录，D 补跑受内存保护阻止。尚未证明仅用本轮仓库从空环境重建全部 SDK，自举验证只覆盖已列阶段。

## 15 份报告

| 报告 | 主要内容 | 文件与在线阅读 | 原文 |
|---|---|---|---|
| 总报告 | 产品与研发基线、修改范围、复用边界、验证方法及未解决问题 | [ku-round17.md](ku-round17.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17.md) |
| 综合验收 | R01–R36 的通过条件、证据来源及未覆盖范围 | [ku-round17-acceptance.md](ku-round17-acceptance.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-acceptance.md) |
| 并发验收 | C01–C36、真实重叠区间、过载、恢复和取消仲裁 | [ku-round17-concurrency.md](ku-round17-concurrency.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-concurrency.md) |
| 性能保护 | 冻结程序、交错测量、编译开销、尾延迟及不利样本 | [ku-round17-performance.md](ku-round17-performance.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-performance.md) |
| 编译器与调度 | 公共语义、IR、状态机、帧、轮询、取消与资源所有权 | [ku-round17-answers-AB.md](ku-round17-answers-AB.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-answers-AB.md) |
| 短 TCP | 三代对照、事件登记、系统调用、上下文切换与健康请求 | [ku-round17-short-tcp.md](ku-round17-short-tcp.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-short-tcp.md) |
| 网络能力 | 混合路由、DNS、UDP、TLS、移交及协议边界 | [ku-round17-answers-C.md](ku-round17-answers-C.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-answers-C.md) |
| TLS 与 TCP | 大记录、分段读写、证书校验、取消和资源上限 | [ku-round17-tls.md](ku-round17-tls.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-tls.md) |
| 异步 PostgreSQL | 独立异步入口、工作池、连接重置与文件等待 | [ku-round17-pg.md](ku-round17-pg.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-pg.md) |
| 六语言实库 | 历史库与陌生库逐项结果、Axios、外部对象与通信开销 | [ku-round17-interop.md](ku-round17-interop.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-interop.md) |
| 外部接口与调用成本 | 自动绑定、回调、对象生命周期、热调用与冷装载 | [ku-round17-answers-DE.md](ku-round17-answers-DE.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-answers-DE.md) |
| 六语言订单与恢复 | 满载拒绝、冷首单超时、未知结果不重放与独立新单 | [ku-round17-order.md](ku-round17-order.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-order.md) |
| 冷装载对照 | 两个纯桥的构建期绑定实验及未采用的依据 | [ku-round17-cold-bind.md](ku-round17-cold-bind.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-cold-bind.md) |
| 长期维护 | 性能保护、依赖、实现成本、工具链重建和自举边界 | [ku-round17-answers-F.md](ku-round17-answers-F.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-answers-F.md) |
| 工具链与接口 | 独立使用、回退、读写、移交、借用与平台限制 | [ku-round17-use.md](ku-round17-use.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-17/ku-round17-use.md) |

## 120 个技术问题

每篇问答按 Q 编号设置标题。点击下表的文件名可定位到该组首题，末列可直达该组最后一题。

| 题号 | 主题 | 首题所在报告 | 末题 |
|---|---|---|---|
| Q1–Q15 | 公共操作、IR、异步状态机与新增功能成本 | [ku-round17-answers-AB.md](ku-round17-answers-AB.md#q1) | [Q15](ku-round17-answers-AB.md#q15) |
| Q16–Q35 | 运行时、任务帧、取消、轮询与描述符 | [ku-round17-answers-AB.md](ku-round17-answers-AB.md#q16) | [Q35](ku-round17-answers-AB.md#q35) |
| Q36–Q40 | 三代短 TCP 对照及事件登记 | [ku-round17-short-tcp.md](ku-round17-short-tcp.md#q36) | [Q40](ku-round17-short-tcp.md#q40) |
| Q41–Q52 | 混合负载、解析、TLS、协议接管 | [ku-round17-answers-C.md](ku-round17-answers-C.md#q41) | [Q52](ku-round17-answers-C.md#q52) |
| Q53–Q85 | 六语言绑定、对象与回调 | [ku-round17-answers-DE.md](ku-round17-answers-DE.md#q53) | [Q85](ku-round17-answers-DE.md#q85) |
| Q86–Q100 | 调用成本、宿主、传输与冷启动 | [ku-round17-answers-DE.md](ku-round17-answers-DE.md#q86) | [Q100](ku-round17-answers-DE.md#q100) |
| Q101–Q120 | 性能保护、依赖、维护及自举 | [ku-round17-answers-F.md](ku-round17-answers-F.md#q101) | [Q120](ku-round17-answers-F.md#q120) |

## 建议重点审核的问题

1. 在同步路径保持按需初始化的前提下，哪些所有权转移、失败和取消边可以直接由公共 IR 给出？
2. 连接登记与操作等待分离后，如何同时验证短 TCP 成本、健康请求尾延迟和旧描述符事件隔离？
3. 六库首单的装载成本中，哪些可以在构建时安全消除，同时保持两秒截止、无默认预热、未知结果不重放？
4. 面对可写指针、泛型实例方法和动态对象，哪些信息必须由调用方显式声明才能保证资源安全？

## 阅读说明

相对源码位置和收据名称保留用于定位原始依据。涉及本地路径、具体实现或执行脚本的部分已转成文字说明。表格保留实测数据、失败和未采用方案。本分支不提供底层源码、原始日志、私库连接信息、运行套件或测试脚本。
