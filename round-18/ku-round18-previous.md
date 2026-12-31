# 第十七轮 120 问与第十八轮核查对照

原题、分组及答案均以[第十七轮固定目录](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/README.md)为准。报告提交 `9f84d0cb0e627650b2578837554dd3468e4d1707`，产品提交 `cff96052ff4f`，研发提交 `2c0ae897ed0f`。

点击左列题号可读当时的完整回答。右列为第十八轮相关问题，按主题对应，一题可涉及多个核查点。这里收录 15 份历史报告中承担问答的 5 份，共 7 组、120 道原题。题号覆盖数与验收通过数分开计算。

## Q1–Q15　公共操作、IR、异步状态机与新增功能成本

独立 Task 的四种 HTTP 请求形式采用公共描述。请求字段选择从旧后端移入公共 IR，无法证明时保留完整请求。解释器、普通 LLVM、独立 Task 仍有各自的执行或降级部分，不能将共享输入等同于共用一份控制流。见[架构](ku-round18-architecture.md)。

| 上轮原答 | 原问题 | 本轮对应问题 |
|---|---|---|
| [Q1](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q1) | 第十七轮最终还存在几套能够独立决定语言语义的执行路径？ | Q01 |
| [Q2](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q2) | 哪些重复实现已经真正删除？ | Q04 |
| [Q3](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q3) | 哪些只是增加了公共包装？ | Q01、Q04 |
| [Q4](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q4) | Task 是否仍然需要独立识别普通表达式？ | Q03 |
| [Q5](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q5) | Task 能否由公共 IR 自动转换？ | Q02、Q05 |
| [Q6](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q6) | 哪些转换算法实际借鉴了 Rust？ | Q05 |
| [Q7](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q7) | 哪些原有实现优于参考实现？ | Q11、Q89 |
| [Q8](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q8) | 新增普通语言功能还需要修改多少处？ | Q07 |
| [Q9](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q9) | 新增网络等待操作还需要修改多少处？ | Q08 |
| [Q10](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q10) | 新增第三方调用类型还需要修改多少处？ | Q09、Q46 |
| [Q11](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q11) | 是否仍存在 check 通过、run 或 build 拒绝的合法组合？ | Q06、Q99 |
| [Q12](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q12) | 编译器构建时能够发现哪些遗漏？ | Q12 |
| [Q13](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q13) | 哪些地方仍然只能靠人工检查？ | Q12、Q99 |
| [Q14](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q14) | 公共语义分析增加了多少编译时间和内存？ | Q10 |
| [Q15](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q15) | 未来自举时哪些逻辑可以直接复用？ | Q95、Q96 |

## Q16–Q35　运行时、任务帧、取消、轮询与描述符

独立 TCP 与出站 HTTP 共享拨号实现。调度实例、任务帧和恢复入口仍有区别。帧复用沿用有界策略，不能把上轮 serial100 的计数套用到其他执行入口。过载后是否恢复要分别看底层调用是否实际结束、名额是否归还以及进程资源。见[架构](ku-round18-architecture.md)及[决策记录](ku-round18-decisions.md)。

| 上轮原答 | 原问题 | 本轮对应问题 |
|---|---|---|
| [Q16](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q16) | 解释器和 LLVM 现在分别使用哪些调度实现？ | Q13、Q14 |
| [Q17](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q17) | 哪些调度逻辑实际共享同一份源码？ | Q13 |
| [Q18](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q18) | HTTP 和独立 Task 为什么仍需不同的部分？ | Q14 |
| [Q19](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q19) | 有多少套任务状态转换实现？ | Q13、Q14 |
| [Q20](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q20) | 是否能够继续合并？ | Q14、Q99 |
| [Q21](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q21) | 当前任务创建需要多少次分配？ | Q15、Q16 |
| [Q22](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q22) | 立即完成的异步函数是否仍然分配完整任务帧？ | Q15 |
| [Q23](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q23) | serial100 实际发生多少次分配与释放？ | Q16 |
| [Q24](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q24) | 等待过程中是否仍占用计算线程？ | Q17、Q18、Q19 |
| [Q25](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q25) | 是否仍存在无效 poll？ | Q21、Q22 |
| [Q26](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q26) | 网络事件到任务恢复经过多少次队列和唤醒？ | Q21、Q22 |
| [Q27](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q27) | 任务被重复通知时是否会重复入队？ | Q22 |
| [Q28](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q28) | 取消和完成同时发生时由谁决定最终状态？ | Q20、Q30 |
| [Q29](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q29) | 如何防止迟到结果进入复用槽位？ | Q31 |
| [Q30](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q30) | 当前哪些结构仍需全量扫描？ | Q21 |
| [Q31](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q31) | 是否存在锁竞争热点？ | Q22 |
| [Q32](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q32) | 是否存在等待大量任务导致线性成本增长？ | Q21、Q22 |
| [Q33](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q33) | 当前资源池会不会无限保留峰值容量？ | Q24、Q25 |
| [Q34](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q34) | 真实过载后能否回到原始资源水平？ | Q25 |
| [Q35](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-AB.md#q35) | 哪些改进来自 Go 或 Rust 的实际实现？ | Q13、Q14 |

## Q36–Q40　三代短 TCP 对照及事件登记

保留按代次区分的单向就绪登记。长期保留边沿事件的方案仍有丢失提前到达的就绪通知风险。短连接 CPU、事件登记和同服务健康请求尾延迟须分别比较。第十七轮报告中的跨代百分比没有作为本轮测量复用。见[决策记录](ku-round18-decisions.md)。

| 上轮原答 | 原问题 | 本轮对应问题 |
|---|---|---|
| [Q36](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-short-tcp.md#q36) | 短 TCP 的 43.54% 回退最终定位到哪些主要成本？ | Q26 |
| [Q37](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-short-tcp.md#q37) | 每次 TCP 请求需要多少次事件登记和撤销？ | Q29、Q31 |
| [Q38](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-short-tcp.md#q38) | 同一连接能否跨多次操作复用登记？ | Q29 |
| [Q39](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-short-tcp.md#q39) | 是否仍需要无效的描述符查询？ | Q26、Q29 |
| [Q40](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-short-tcp.md#q40) | 用户态唤醒和内核通知各占多少成本？ | Q26、Q27 |

## Q41–Q52　混合负载、解析、TLS、协议接管

在服务处理器可确认时按实际读取字段构造请求，保留解析和资源上限。解析器可合并进行中的工作，拨号在总截止内分配候选时间。HTTP 移交仍限专用入口，不能从明文 TCP 直接推导 TLS 接管和预读移交能力。见[架构](ku-round18-architecture.md)及[决策记录](ku-round18-decisions.md)。

| 上轮原答 | 原问题 | 本轮对应问题 |
|---|---|---|
| [Q41](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q41) | 同一服务中的 Timer 为什么会影响 TCP？ | Q28 |
| [Q42](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q42) | 能否按路由自动选择？ | Q28 |
| [Q43](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q43) | 是否保持 100 个真实并发等待？ | Q17、Q38 |
| [Q44](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q44) | 慢请求期间的实际延迟？ | Q27 |
| [Q45](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q45) | DNS 请求是否合并？ | Q32 |
| [Q46](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q46) | 单个 DNS 调用取消是否影响其他调用？ | Q32 |
| [Q47](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q47) | TLS 能否真正挂起？ | Q34 |
| [Q48](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q48) | 纯 TCP 是否新增开销？ | Q35 |
| [Q49](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q49) | 内置 HTTP 是否能够安全移交连接？ | Q36 |
| [Q50](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q50) | 预读、截止和取消如何交接？ | Q30、Q36 |
| [Q51](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q51) | 公共 API 能否支撑第三方协议？ | Q37 |
| [Q52](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-C.md#q52) | 哪些需求仍需要核心支持？ | Q36、Q37 |

## Q53–Q85　六语言绑定、对象与回调

新一组 18 个目标与历史两组分开。候选 B、C 的实际业务分别完成 11、14 项，普通直接调用分别完成 5、7 项。自动选中 Python 模块减少了安装步骤，动态接口仍有额外的调用组织。Axios 原业务和补充用例覆盖 24 个需求点，普通创建实例写法仍缺导出。见[原生库](ku-round18-native-interop.md)和[动态库](ku-round18-dynamic.md)。

| 上轮原答 | 原问题 | 本轮对应问题 |
|---|---|---|
| [Q53](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q53) | 当前每种语言的完整接入链路是什么？ | Q44、Q45 |
| [Q54](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q54) | 安装一个从未见过的库需要经过哪些步骤？ | Q45 |
| [Q55](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q55) | 哪些步骤已经完全自动化？ | Q46、Q70 |
| [Q56](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q56) | 哪些步骤仍然要求人工声明？ | Q47 |
| [Q57](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q57) | 哪些步骤仍然要求手写包装？ | Q47、Q69 |
| [Q58](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q58) | 哪些问题能够通过原语言工具链直接解决？ | Q45、Q59、Q60 |
| [Q59](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q59) | 是否仍然需要导出大型库的完整 AST？ | Q60 |
| [Q60](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q60) | 能否只分析用户实际使用的调用？ | Q60 |
| [Q61](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q61) | 大型 C++ 库实际接入时的内存峰值是多少？ | Q60 |
| [Q62](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q62) | 遇到一个不支持的成员是否影响整个库？ | Q46、Q60 |
| [Q63](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q63) | C 指针的长度和释放方如何确定？ | Q59 |
| [Q64](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q64) | C++ 重载与模板如何选择？ | Q60 |
| [Q65](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q65) | Rust 泛型和重新导出如何处理？ | Q61 |
| [Q66](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q66) | Go 接口、多返回值和对象如何处理？ | Q62 |
| [Q67](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q67) | Python 无静态声明的对象如何连续调用？ | Q51、Q63 |
| [Q68](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q68) | JavaScript 复杂类型声明如何解析？ | Q46、Q57 |
| [Q69](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q69) | Promise 是否已经能自动进入 Ku 异步等待？ | Q57 |
| [Q70](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q70) | 普通用户是否仍需要 workers.Open 或 Post？ | Q49、Q57 |
| [Q71](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q71) | 是否仍然需要手动打包 JSON 参数？ | Q50 |
| [Q72](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q72) | 外部对象离开作用域能否自动释放 Ku 持有的引用？ | Q52、Q53 |
| [Q73](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q73) | 哪些对象仍需要显式释放，具体原因是什么？ | Q53、Q66 |
| [Q74](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q74) | 外部对象移动后旧引用是否失效？ | Q52、Q66 |
| [Q75](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q75) | 对象跨 Task 如何保护宿主归属？ | Q52、Q66 |
| [Q76](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q76) | 六种语言的回调分别支持到什么程度？ | Q65 |
| [Q77](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q77) | 回调取消后如何避免悬空引用？ | Q58、Q65、Q66 |
| [Q78](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q78) | 任意二进制数据能否无损传递？ | Q86 |
| [Q79](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q79) | 六种语言当前有多少具体第三方库专用分支？ | Q48 |
| [Q80](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q80) | 删除这些专用分支会影响哪些能力？ | Q48、Q73 |
| [Q81](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q81) | Axios 的完整业务调用是否成功？ | Q67 |
| [Q82](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q82) | 使用 Axios 实际需要用户写多少行额外接入代码？ | Q68 |
| [Q83](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q83) | 新的陌生库首次自动接入成功率是多少？ | Q70、Q71 |
| [Q84](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q84) | 在完全不修改 Ku 产品代码的情况下能接入多少目标？ | Q70、Q72 |
| [Q85](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q85) | 普通开发者和 AI 能否仅依靠接口信息独立完成调用？ | Q74 |

## Q86–Q100　调用成本、宿主、传输与冷启动

首单、独立进程初始化、稳态循环与大块传输分别计量。候选 C 的 C22 在不放宽两秒截止的十次全新副本中成功 9 次，第一窗 504，仍判失败。独立新单与旧单重发分开核对。见[冷启动与传输](ku-round18-cold-start.md)和[动态库](ku-round18-dynamic.md)。

| 上轮原答 | 原问题 | 本轮对应问题 |
|---|---|---|
| [Q86](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q86) | 六种语言首次调用时间分别是多少？ | Q75 |
| [Q87](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q87) | 每种语言热调用时间是多少？ | Q85 |
| [Q88](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q88) | 各自相对原语言直接调用增加多少绝对成本？ | Q84、Q85 |
| [Q89](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q89) | JavaScript 每次普通调用实际经过几次跨进程通信？ | Q84 |
| [Q90](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q90) | Python 是否存在可以消除的重复查找？ | Q85 |
| [Q91](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q91) | 复杂对象读取一个属性需要多少次通信？ | Q55 |
| [Q92](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q92) | 返回大型对象是否产生不必要的完整序列化？ | Q54、Q55 |
| [Q93](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q93) | 一次 4 MiB 二进制往返发生多少次可确认的复制？ | Q86 |
| [Q94](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q94) | 是否能够自动回收最后一次使用后的宿主引用？ | Q53、Q66 |
| [Q95](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q95) | 冷启动时进程创建、动态库加载、绑定和业务执行分别用时多少？ | Q75、Q79 |
| [Q96](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q96) | 未使用的外库是否产生任何启动成本？ | Q87、Q88 |
| [Q97](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q97) | 未使用的外库是否增加应用交付大小？ | Q87、Q88 |
| [Q98](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q98) | 哪些原生库可以在不改变语义的情况下减少动态装载？ | Q80 |
| [Q99](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q99) | 默认未经预热的六语言首次冷报价是否已经通过？ | Q81、Q82 |
| [Q100](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-DE.md#q100) | 宿主崩溃、调用超时、结果未知时是否可能错误重放业务？ | Q58、Q83 |

## Q101–Q120　性能保护、依赖、维护及自举

新增操作的改动成本要区分共用描述、运行库和代码生成。独立重建与复用固定组件也分别核对，局部复现无法证明所有目标在空环境中都可重建。既有基准不覆盖所有程序，本轮未验证和未采用项目依据各自证据保留。见[架构](ku-round18-architecture.md)和[决策记录](ku-round18-decisions.md)。

| 上轮原答 | 原问题 | 本轮对应问题 |
|---|---|---|
| [Q101](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q101) | 哪些历史性能优化得到完整保留？ | Q89、Q91 |
| [Q102](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q102) | 哪些指标实际退化？ | Q90、Q92、Q93 |
| [Q103](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q103) | 哪些优化经过多窗口对照确认有效？ | Q89、Q90 |
| [Q104](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q104) | 哪些优化曾尝试但最终撤销？ | Q101 |
| [Q105](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q105) | 为什么撤销？ | Q101 |
| [Q106](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q106) | 本轮删除了多少重复产品逻辑？ | Q04、Q97 |
| [Q107](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q107) | 新增代码中有多少属于通用产品实现，有多少属于测试？ | Q97 |
| [Q108](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q108) | 当前第三方运行库依赖分别是什么？ | Q98 |
| [Q109](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q109) | 有哪些依赖可以在未来安全减少？ | Q98 |
| [Q110](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q110) | 本轮是否改变了 Ku 普通程序的环境要求？ | Q87、Q95、Q98 |
| [Q111](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q111) | 是否新增用户需要学习的语法、配置或特殊规则？ | Q49、Q100 |
| [Q112](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q112) | 哪些开发工作仍依赖历史工具或历史构建夹具？ | Q95、Q96 |
| [Q113](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q113) | 当前 SDK 可以从哪些源码独立重建？ | Q95、Q96 |
| [Q114](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q114) | 未来自举最重要的阻碍是什么？ | Q95、Q96、Q104 |
| [Q115](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q115) | 如果继续新增 100 个普通标准库函数，哪些底层代码仍然需要重复修改？ | Q07、Q08 |
| [Q116](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q116) | 如果继续接入 100 个新的第三方库，官方需要维护多少专用代码？ | Q09、Q73 |
| [Q117](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q117) | 当前哪些设计仍然可能在后续开发中造成反复返工？ | Q99、Q104 |
| [Q118](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q118) | 如果允许重新设计其中一项，你认为哪一项最值得改？ | Q104 |
| [Q119](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q119) | 该判断的源码和实际测试依据是什么？ | Q99、Q102、Q103 |
| [Q120](https://github.com/fengyanweb/ku/blob/9f84d0cb0e627650b2578837554dd3468e4d1707/round-17/ku-round17-answers-F.md#q120) | 在不牺牲四项语言原则的前提下，还有哪些值得继续采用的成熟实现？ | Q101、Q104 |
