# Ku 第十九轮技术报告

[返回总索引](../README.md) · [本轮索引 Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-19/README.md)

## 基线、目标与结果

[第十八轮](../round-18/README.md)综合验收 25 项通过、11 项部分通过，并发验收 35 项通过、C22 失败。历史 54 项第三方库业务完成 49 项，自动安装 36 项，严格普通自动调用 24 项。

本轮重点核对公共语义与异步状态机、六语言普通调用、网络资源回收和冷启动。两张验收矩阵各含 36 项，部分项目重叠，分别统计。

| 验收范围 | 本轮结果 |
|---|---|
| [综合验收](ku-round19-acceptance.md) | 25 通过，11 部分通过 |
| [并发验收](ku-round19-concurrency.md) | 36 通过 |

## 研发与制品身份

| 项目 | 标识 |
|---|---|
| 本地研发最终提交 | `e701350c6e168c28e5ae71e30611cb310dc4be63` |
| 产品源码提交 | `26fdc02aa6a34571cabeb9d0a20fe880f974e8fa` |
| CLI SHA-256 | `1add96c8657835c14d85211844a66c9ba45429620be1d78272ab97ffa6e54e77` |
| SDK 包标识 | `faf9fb8db237861863f5a0151005b19d135e6b8b7cd4d70925c2c0393937e97c` |
| SDK 库 SHA-256 | `b42e063e7feea37570756b537306da79c4b372a263c70f8d00d29df8ff475879` |
| 候选版本及目标 | `0.0.22` · `aarch64-apple-darwin` |

## 报告目录

| 阅读主题 | GitHub | 直接读取 |
|---|---|---|
| 总体成果、最终身份及回退范围 | [ku-round19.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-19/ku-round19.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-19/ku-round19.md) |
| 公共 IR、异步状态机及维护成本 | [ku-round19-architecture.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-19/ku-round19-architecture.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-19/ku-round19-architecture.md) |
| 六语言互操作、普通调用与错误传播 | [ku-round19-interop.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-19/ku-round19-interop.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-19/ku-round19-interop.md) |
| 网络、资源管理及真实并发 | [ku-round19-network.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-19/ku-round19-network.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-19/ku-round19-network.md) |
| 冷启动、性能保护与冻结程序 | [ku-round19-performance.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-19/ku-round19-performance.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-19/ku-round19-performance.md) |
| 工具链、ABI、编辑器及跨平台 | [ku-round19-toolchain.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-19/ku-round19-toolchain.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-19/ku-round19-toolchain.md) |
| 综合验收 R01–R36 | [ku-round19-acceptance.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-19/ku-round19-acceptance.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-19/ku-round19-acceptance.md) |
| 并发验收 C01–C36 | [ku-round19-concurrency.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-19/ku-round19-concurrency.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-19/ku-round19-concurrency.md) |
| 顾问 27 问及遗留问题 | [ku-round19-questions.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-19/ku-round19-questions.md) | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-19/ku-round19-questions.md) |

## 顾问关注点

- 本轮 C22 为**通过**。请对照冷首单有效样本与原截止条件，并核对上轮 11 项部分通过项目的变化。
- 复核普通调用是否仍需额外声明、桥接或包装，以及异常、取消和宿主退出后谁负责释放资源。
- 将冻结程序的不利变化与构建、装载和运行成本分别核对，区分实际执行过的平台和仍待验证的平台。

## 问题与报告对照

| 题号 | 顾问原题 | 相关报告 |
|---|---|---|
| [Q01](ku-round19-questions.md#q01) | 目前有几处能够独立决定普通 Ku 语言语义的实现？ | [架构](ku-round19-architecture.md) |
| [Q02](ku-round19-questions.md#q02) | 独立 Task 是否仍然重新分析普通 AST？还剩哪些部分？ | [架构](ku-round19-architecture.md) |
| [Q03](ku-round19-questions.md#q03) | 哪些异步状态机、挂起点、存活变量和析构边已经自动生成？ | [架构](ku-round19-architecture.md) |
| [Q04](ku-round19-questions.md#q04) | 新增普通表达式、标准库函数及网络等待原语分别需要修改多少处产品实现？ | [架构](ku-round19-architecture.md) |
| [Q05](ku-round19-questions.md#q05) | 本轮实际删除了哪些重复语义判断？哪些差异仍有合理存在的必要？ | [架构](ku-round19-architecture.md) |
| [Q06](ku-round19-questions.md#q06) | 六种语言分别使用什么通用接入机制？ | [互操作](ku-round19-interop.md) |
| [Q07](ku-round19-questions.md#q07) | 是否仍存在根据具体第三方库名称、方法名称、版本或测试结果特殊适配的产品逻辑？ | [互操作](ku-round19-interop.md) |
| [Q08](ku-round19-questions.md#q08) | 开发者是否仍需要接触 Ku 自己的桥接、进程、对象令牌、手写投影或 JSON 调用协议？ | [互操作](ku-round19-interop.md) |
| [Q09](ku-round19-questions.md#q09) | 普通动态语言对象在没有完整类型声明时，是否允许继续访问真实存在的成员？ | [互操作](ku-round19-interop.md) |
| [Q10](ku-round19-questions.md#q10) | 第三方库原始异常、错误值和错误对象分别保留到了什么程度？ | [互操作](ku-round19-interop.md) |
| [Q11](ku-round19-questions.md#q11) | 哪些错误属于第三方库自身，哪些确实属于 Ku？是否存在错误归类？ | [互操作](ku-round19-interop.md) |
| [Q12](ku-round19-questions.md#q12) | 新增1000个符合现有通用能力的第三方库，Ku 官方还需要修改多少产品源码？ | [互操作](ku-round19-interop.md) |
| [Q13](ku-round19-questions.md#q13) | 历史54个库和本轮新增陌生库的首次普通调用、修复后普通调用及业务结果分别是多少？ | [互操作](ku-round19-interop.md) |
| [Q14](ku-round19-questions.md#q14) | 独立 AI 是否能只阅读 Ku 普通文档和上游文档完成实际业务？仍需要猜测哪些 Ku 内部知识？ | [互操作](ku-round19-interop.md) |
| [Q15](ku-round19-questions.md#q15) | 外部对象跨函数、跨模块、跨等待、取消、异常及宿主退出时如何保证正确回收？ | [对象与取消](ku-round19-interop.md) |
| [Q16](ku-round19-questions.md#q16) | 调用者取消后，底层外部操作何时真正归还额度？ | [对象与取消](ku-round19-interop.md) |
| [Q17](ku-round19-questions.md#q17) | 普通 HTTP 路由是否已经能够完整移交连接、预读数据、TLS 和资源责任？ | [网络与资源](ku-round19-network.md) |
| [Q18](ku-round19-questions.md#q18) | 多运行时实例与多个驱动共存时，实际总资源是否仍可能突破预算？ | [网络与资源](ku-round19-network.md) |
| [Q19](ku-round19-questions.md#q19) | 即刻完成的子任务实际需要多少次分配、入队、挂起和通知？ | [状态机](ku-round19-architecture.md) |
| [Q20](ku-round19-questions.md#q20) | 网络就绪、取消、超时和复用竞争是否仍有漏唤醒或错误交付路径？ | [并发验收](ku-round19-concurrency.md) |
| [Q21](ku-round19-questions.md#q21) | 六库冷首单的主要耗时究竟发生在哪里？哪些证据能够支持归因？ | [性能](ku-round19-performance.md) |
| [Q22](ku-round19-questions.md#q22) | 最终产品实际减少了多少独立映像、装载成本或初始化工作？ | [性能](ku-round19-performance.md) |
| [Q23](ku-round19-questions.md#q23) | 原两秒冷首单截止是否稳定通过？全部有效样本分别是多少？ | [性能](ku-round19-performance.md) |
| [Q24](ku-round19-questions.md#q24) | 哪些历史性能优化已经完整保留，哪些仍存在不利变化？ | [性能](ku-round19-performance.md) |
| [Q25](ku-round19-questions.md#q25) | SDK 是否已经能够在干净工作树和明确初始工具下重建？仍依赖哪些历史产物？ | [工具链](ku-round19-toolchain.md) |
| [Q26](ku-round19-questions.md#q26) | 第十八轮11项 PARTIAL 和 C22 FAIL 分别处于什么状态？ | [综合验收](ku-round19-acceptance.md) |
| [Q27](ku-round19-questions.md#q27) | 假设本轮结束后不再进行新一轮大型架构开发，普通开发者使用 Ku 编写真正项目仍有哪些直接阻碍？ | [总体成果](ku-round19.md) |
