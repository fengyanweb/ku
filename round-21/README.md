# Ku 第二十一轮技术报告

[历轮目录](../README.md) · [本页 Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/README.md) · [上轮结论](../round-20/README.md)

本轮重点核实同一段程序在检查、解释、LLVM 和服务中能否得到一致结果，六种语言的库能否按原语义直接调用，以及资源受限时是否仍能及时处理请求。综合矩阵 24 通过，12 部分通过，并发矩阵 36 通过。专项不计入两个原分母。

上轮研发 d232e0c1，产品 4dca816e，CLI f7d5bf59，SDK 44292db1。本轮研发 54686fc0eeaf，产品 b9d0f1775451，CLI 7bf3deb1c3bb，SDK dbf2eb0cee6d，库 e6755e1b3663。这里记录的是本地候选，版本字段仍为 0.0.22。

本轮合并了一部分绑定与字段判断，修复普通函数构造 HTTP 响应的差异，增加既有 TLS 会话上的协议移交，缩窄外部调用的资源持有期。请评审者重点检查独立 Task 的二次语义判断、回调退役、真实业务和直接调用之间的差别，以及负载下不利窗口的证据。原始失败、补充结果与未执行的目标分列在对应报告中。

| 报告 | 复核内容 | 原文 |
|---|---|---|
| [ku-round21.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-21/ku-round21.md) | 本轮目标、实际改动、旧问题与工程判断 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/ku-round21.md) |
| [ku-round21-architecture.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-21/ku-round21-architecture.md) | 公共 IR、词法绑定、任务语义、响应构造与剩余差异 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/ku-round21-architecture.md) |
| [ku-round21-interop.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-21/ku-round21-interop.md) | 六语言 90 项逐项原始业务、额外声明、包装和单独补验 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/ku-round21-interop.md) |
| [ku-round21-lifecycle.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-21/ku-round21-lifecycle.md) | 外部对象、回调、额度、异常及进程退出 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/ku-round21-lifecycle.md) |
| [ku-round21-network.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-21/ku-round21-network.md) | 连接移交、TLS 状态、预读、取消和排空 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/ku-round21-network.md) |
| [ku-round21-cold.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-21/ku-round21-cold.md) | 六库满载冷启动、失败耗时、修复和十窗实测 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/ku-round21-cold.md) |
| [ku-round21-performance.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-21/ku-round21-performance.md) | 同机交错样本、尾延迟、资源、冻结程序及不利变化 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/ku-round21-performance.md) |
| [ku-round21-toolchain.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-21/ku-round21-toolchain.md) | ABI、独立装配、融合重建、平台与原始差异 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/ku-round21-toolchain.md) |
| [ku-round21-acceptance.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-21/ku-round21-acceptance.md) | 原始综合矩阵、专项证据与未关闭项目 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/ku-round21-acceptance.md) |
| [ku-round21-concurrency.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-21/ku-round21-concurrency.md) | 原始并发矩阵、负载、限制与中断 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/ku-round21-concurrency.md) |
| [ku-round21-questions.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-21/ku-round21-questions.md) | 完整 40 个技术问题及逐题回答 | [Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-21/ku-round21-questions.md) |

## 问题定位

- [Q01](ku-round21-questions.md#q01) 本轮结束后，解释器、普通LLVM、HTTP服务和独立Task各自还有哪些能够独立改变Ku语言语义的判断？
- [Q02](ku-round21-questions.md#q02) 本轮真正删除了哪些重复语义实现？
- [Q03](ku-round21-questions.md#q03) 独立Task是否仍然直接重新分析普通AST？
- [Q04](ku-round21-questions.md#q04) 外部对象取值后声明局部异步HTTP处理器的原始失败程序是否已经原样通过？
- [Q05](ku-round21-questions.md#q05) 编译器目前如何保证插入清理块、条件析构以及挂起点之后，原来的变量和函数绑定身份仍然正确？
- [Q06](ku-round21-questions.md#q06) 假设现在增加一个新表达式、一个普通库函数和一个网络等待操作，各自需要修改多少处独立语言判断？
- [Q07](ku-round21-questions.md#q07) 普通第三方函数调用后，Ku实际如何取得返回对象？
- [Q08](ku-round21-questions.md#q08) 当Ku用户没有写await时，是否还存在任何旧入口会因为类型声明、安装方式、返回类型或模块位置而自动等待业务完成？
- [Q09](ku-round21-questions.md#q09) 相同JavaScript模块有无类型声明、模块函数与实例方法、直接等待与稍后等待的全部差分测试结果是什么？
- [Q10](ku-round21-questions.md#q10) JavaScript的this、getter、索引表达式、参数及实际函数调用如何保证按原顺序且仅执行一次？
- [Q11](ku-round21-questions.md#q11) Python协程、JavaScript Promise及普通同步函数是否完全保持各自的原生起始行为？
- [Q12](ku-round21-questions.md#q12) 外部对象原始引用目前可以在哪些位置合法保存、回传和跨挂起使用？
- [Q13](ku-round21-questions.md#q13) 现有any和外部对象是否复用了能够安全共享的部分？
- [Q14](ku-round21-questions.md#q14) 变量声明、已有变量重新赋值、函数参数和返回值的目标类型推断是否已经统一？
- [Q15](ku-round21-questions.md#q15) 第三方库异常、原生业务错误、Ku派发失败、Ku转换失败及执行结果未知，现在如何准确区分？
- [Q16](ku-round21-questions.md#q16) 真实第三方业务已经发生副作用后，如果出现超时、取消、宿主中断或者转换失败，是否可能重复执行？
- [Q17](ku-round21-questions.md#q17) XlsxWriter 3.2.3在相同环境下原生安装和Ku安装分别经过了哪些阶段，实际失败责任属于谁？
- [Q18](ku-round21-questions.md#q18) 90项第三方业务中，目前严格普通调用、模块选择、额外声明、内部桥接、手写包装、Ku未支持及上游问题各有多少？
- [Q19](ku-round21-questions.md#q19) 第二十轮14项额外声明及3项手写包装，本轮分别消除了多少？
- [Q20](ku-round21-questions.md#q20) 产品源码是否还存在针对第三方业务库名称、版本、方法、业务输入或者测试结果的专用实现？
- [Q21](ku-round21-questions.md#q21) 当前C和C++在用户只调用一个函数时，实际分析多少头文件、声明和模板？
- [Q22](ku-round21-questions.md#q22) 能否由原生编译器完成重载、模板、参数以及返回类型判断，而不要求Ku用户手工复制原始签名？
- [Q23](ku-round21-questions.md#q23) 对于完全不透明的第三方对象，如果用户只需要创建、调用及交回原库，Ku是否仍然要求了解其内部布局或完整释放方式？
- [Q24](ku-round21-questions.md#q24) 原生结构体、可写数组、参数数组、输出指针和长度明确的二进制返回值目前是否具备通用能力？
- [Q25](ku-round21-questions.md#q25) 原生回调、跨线程回调、迟到回调和宿主退出竞争如何防止访问已经释放的Ku对象？
- [Q26](ku-round21-questions.md#q26) 当前Rust运行时、LLVM独立Task、HTTP驱动和外部受管宿主是否具有明确的应用级资源总量控制？
- [Q27](ku-round21-questions.md#q27) 调用方取消等待后，底层工作仍在运行时，具体由谁持有资源，在哪一个实际事件发生后才归还额度？
- [Q28](ku-round21-questions.md#q28) 大量发起但不等待的第三方异步操作，如何在保持原语言语义的情况下保护Ku受管资源？
- [Q29](ku-round21-questions.md#q29) Ku主程序返回、异常退出或者被强制终止后，哪些受管外部宿主及后代已经实际回收？
- [Q30](ku-round21-questions.md#q30) 长期存活进程经过多批正常、取消、异常及恢复后，RSS、文件描述符、线程和外部引用数量是否达到稳定平台？
- [Q31](ku-round21-questions.md#q31) 串行100次立即完成子任务的物理帧、入队、工作通知、实际系统唤醒、挂起和恢复分别是多少？
- [Q32](ku-round21-questions.md#q32) 已有HTTPS连接完成协议切换后，是否真正保持原TLS会话、原加密状态及尚未交付的数据？
- [Q33](ku-round21-questions.md#q33) C22的第一次失败真正消耗了多少时间在工作进程创建、映像装载、宿主启动、模块导入、真实业务和结果确认？
- [Q34](ku-round21-questions.md#q34) 为什么过去第十八轮和第二十轮出现第一次失败，而后续大部分窗口成功？
- [Q35](ku-round21-questions.md#q35) 第二十一轮最终候选是否在原250/2000/3200毫秒限制以及原始满载顺序下通过全部冷首单？
- [Q36](ku-round21-questions.md#q36) 健康请求P99、短TCP CPU、Task墙钟、小程序修改构建和JavaScript 4MiB首启是否存在可重复的真实产品退化？
- [Q37](ku-round21-questions.md#q37) 所有历史已经完成的性能优化是否仍然有效？
- [Q38](ku-round21-questions.md#q38) 现有150条ABI合同在元数据、真实编译、链接、运行、错误和释放阶段分别覆盖了多少？
- [Q39](ku-round21-questions.md#q39) 完整融合工具链是否能够从明确源码和构建输入重新生成？
- [Q40](ku-round21-questions.md#q40) 假设本轮结束后不再安排大型架构研发，普通开发者和AI现在编写真正的Ku项目时，还会遇到哪些由Ku自身造成的直接障碍？
