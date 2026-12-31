# Ku 第十八轮技术报告

候选 ship18c 已在独立环境验证，严格验收未通过。上轮研发 2c0ae897ed0f、产品 cff96052ff4f、CLI 66758767eac8、SDK 87e6197bf100。本轮产品 9fc332dabfe2，研发与测试 b42bb44a733b，CLI 5e042494ddd2，SDK 4bd768070d33。均为研发身份，不改变公开发行版本。

[全部轮次](../README.md) · [本页 GitHub](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/README.md) · [本页 Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/README.md)

## 先看结论

|原则|进展|边界|
|---|---|---|
|语义一致|公共 HTTP 等待类型、路由字段投影、端口与半关闭|执行表示和拒绝阶段尚未完全合并|
|稳定|等待者可分别取消，私库回收和迟到对象拒绝有记录|未预备首单仍有一次 504，保留执行结果未知，不重放|
|低运行资源|101 次逻辑帧申请，实际分配 3 次。短 TCP 每请求 CPU 273.392 → 259.462 μs|修改构建二十对中有十三对变慢，整套工具增加 146656 B|
|真实高并发|4 个慢同步操作及 128 个在途 Promise 同时存在|健康请求 P99 0.8360 → 0.8503 ms，仅为短窗|

综合 25 项 PASS，R12、R13、R15–R18、R31、R32、R34–R36 仍为 PARTIAL。并发 35 项 PASS，C22 FAIL，十个独立副本九个按时成功。旧的写回、隔离宿主、原有自举工具都在本轮复核。两张矩阵有交集。

六语言覆盖 C、C++、Rust、Go、Python 和 JavaScript。历史组、上一轮陌生组和本轮新增组各 18 个，按业务完成分别为 18、17、14，按严格普通自动调用为 9、8、7。撤回版本和不支持的调用保留在分母。Axios 已有合同通过，直接使用原生成员仍受限。工具链仅 macOS ARM64 完成整套安装实跑。Linux、Windows 与其他 Mac 目标的范围见工具链报告。

保留所有权、显式克隆、直登和有界等待。未恢复旧用户 C 后端、默认装载外部宿主或按库名特判。连续边沿登记有漏通知证据，预热与共享旧映像不能替代冷首单。建议顾问重点复核普通路由连同预读和 TLS 状态的交接、对象重入与回调撤销、同进程多驱动预算和不重放前提下的首次装载。

## 逐篇阅读

|报告|内容|GitHub|直接读取|
|---|---|---|---|
|总览|产品身份、原则、实测结论及限制|[ku-round18.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18.md)|
|编译架构|类型化等待、字段投影、重复逻辑和新增能力的成本|[ku-round18-architecture.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-architecture.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-architecture.md)|
|运行时和网络|帧、调度、DNS、拨号、移交、文件与数据库|[ku-round18-network.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-network.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-network.md)|
|四种原生语言|C、C++、Rust、Go 的安装、生成、对象与 54 项分母|[ku-round18-native-interop.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-native-interop.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-native-interop.md)|
|动态语言与 Axios|Python、JavaScript、实例、声明、Promise、自然调用边界|[ku-round18-dynamic.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-dynamic.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-dynamic.md)|
|装载和跨语言成本|六库首单、订单实测、未知结果、预检对照和传输|[ku-round18-cold-start.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-cold-start.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-cold-start.md)|
|性能对照|36 项对照、构建、分段、健康尾延迟与不利样本|[ku-round18-performance.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-performance.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-performance.md)|
|冻结程序|原版与迁移版、制品与静态指令变化、CPU Task|[ku-round18-frozen.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-frozen.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-frozen.md)|
|并发验收|C01–C36 与并发现场、清理证据|[ku-round18-concurrency.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-concurrency.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-concurrency.md)|
|综合验收|R01–R36、遗留项与原因分类|[ku-round18-acceptance.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-acceptance.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-acceptance.md)|
|工具链与用法|隔离运行和回退、重建、平台、编辑器及初次使用|[ku-round18-toolchain.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-toolchain.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-toolchain.md)|
|决策记录|未采用方案、必须保留的行为和再研究条件|[ku-round18-decisions.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-decisions.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-decisions.md)|
|上一轮复核|120 个历史回答固定链接和问题映射|[ku-round18-previous.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-previous.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-previous.md)|
|本轮问答|104 个原题和逐项回答|[ku-round18-answers.md](https://github.com/fengyanweb/ku/blob/technical-reports/round-18/ku-round18-answers.md)|[Raw](https://raw.githubusercontent.com/fengyanweb/ku/technical-reports/round-18/ku-round18-answers.md)|

## 104 个技术问题

### 公共语义与编译器

- [Q01　当前还有几套可以独立决定 Ku 程序是否合法、能否执行及如何处理所有权的代码路径？](ku-round18-answers.md#q01)
- [Q02　普通程序和 Task 是否已经使用同一份检查后的控制流信息？](ku-round18-answers.md#q02)
- [Q03　Task 是否仍然需要从 AST 重新识别普通表达式、语句块、参数、聚合体及错误出口？](ku-round18-answers.md#q03)
- [Q04　本轮实际删除了哪些重复语义判断？分别列出修改前和修改后的源码位置。](ku-round18-answers.md#q04)
- [Q05　异步状态机的生成有哪些步骤已经自动化，哪些仍然需要手写？](ku-round18-answers.md#q05)
- [Q06　解释器和 LLVM 是否有任何合法程序出现 check 通过但实际运行入口拒绝？](ku-round18-answers.md#q06)
- [Q07　新增一个普通标准库函数现在需要修改多少处？](ku-round18-answers.md#q07)
- [Q08　新增一个真正的底层网络等待操作需要修改多少处？](ku-round18-answers.md#q08)
- [Q09　新增一个此前未见的第三方库，在通用能力支持时需要修改多少产品代码？](ku-round18-answers.md#q09)
- [Q10　公共语义分析增加了多少编译时间、峰值内存和常驻数据？](ku-round18-answers.md#q10)
- [Q11　是否存在为了统一架构而增加的同步调用间接分派、堆分配、字符串查找或动态检查？](ku-round18-answers.md#q11)
- [Q12　当前 ABI、操作描述和组件检查能自动发现哪些遗漏？哪些仍需要人工检查？](ku-round18-answers.md#q12)

### 运行时与资源管理

- [Q13　当前不同执行入口真正共享了哪些调度和等待实现？](ku-round18-answers.md#q13)
- [Q14　哪些物理实现仍然不同？这些差异分别基于什么必要性？](ku-round18-answers.md#q14)
- [Q15　立即完成的异步调用实际需要多少次分配、入队和唤醒？](ku-round18-answers.md#q15)
- [Q16　serial100 的逻辑分配、实际分配、复用、释放是否保持或进一步改善？](ku-round18-answers.md#q16)
- [Q17　100个和128个真实等待分别占用多少线程、任务帧、等待槽和内存？](ku-round18-answers.md#q17)
- [Q18　是否仍存在一个任务等待时占用计算线程，使其他业务无法推进的路径？](ku-round18-answers.md#q18)
- [Q19　哪些等待仍然需要阻塞线程？哪些已经真正进入事件驱动等待？](ku-round18-answers.md#q19)
- [Q20　任务取消后，何时停止交付，何时真正归还资源？两者是否存在错误混用？](ku-round18-answers.md#q20)
- [Q21　目前是否仍有按全部任务、全部连接或全部等待槽进行线性扫描的路径？](ku-round18-answers.md#q21)
- [Q22　调度器中是否仍存在重复入队、空唤醒、无效 poll 和锁竞争热点？](ku-round18-answers.md#q22)
- [Q23　多事件循环和工作窃取是否保持了任务、连接和宿主的正确归属？](ku-round18-answers.md#q23)
- [Q24　多个运行时实例共存时，资源总量是否可能超过预期上限？](ku-round18-answers.md#q24)
- [Q25　经过多次满载、取消、恢复后，哪些资源回到基线，哪些保留高水位，原因是什么？](ku-round18-answers.md#q25)

### 网络与真实高并发

- [Q26　本轮短 TCP 相对第十五、十六和十七轮分别有多少实际变化？](ku-round18-answers.md#q26)
- [Q27　第十七轮健康请求P99增加的原因是否已经定位？证据是什么？](ku-round18-answers.md#q27)
- [Q28　普通路由会不会因为同一个服务中增加了Timer、TCP或其他异步路由而承担额外成本？](ku-round18-answers.md#q28)
- [Q29　是否完成连接级就绪状态实验？目前采用的事件登记方案为什么优于其他候选？](ku-round18-answers.md#q29)
- [Q30　取消、截止、可读、断开同轮出现时，两种主要执行入口是否满足相同的可观察语义？](ku-round18-answers.md#q30)
- [Q31　已经发生但尚未领取的就绪事件如何防止丢失？](ku-round18-answers.md#q31)
- [Q32　DNS 合并、超时和取消是否覆盖解释器、独立 Task 和 HTTP？](ku-round18-answers.md#q32)
- [Q33　多地址连接是否能在统一截止内给后续候选实际机会？](ku-round18-answers.md#q33)
- [Q34　TLS 是否在所有声明支持的异步入口中释放计算线程？](ku-round18-answers.md#q34)
- [Q35　纯明文 TCP 程序为 TLS 能力增加了多少代码体积、动态依赖和运行成本？](ku-round18-answers.md#q35)
- [Q36　默认内置 HTTP 是否已经能将连接、预读数据和资源责任安全交给第三方协议？](ku-round18-answers.md#q36)
- [Q37　第三方开发者是否可以仅使用 Ku 公共接口实现新的网络协议，而不修改 Ku 核心？](ku-round18-answers.md#q37)
- [Q38　真实并发验收中，还有哪些项目只能证明任务被创建，无法证明实际等待重叠？](ku-round18-answers.md#q38)

### 数据库与文件等待

- [Q39　独立异步 PostgreSQL 目前哪些步骤使用实际非阻塞推进，哪些仍占有界工作池？](ku-round18-answers.md#q39)
- [Q40　初次建连是否仍存在同步 DNS、同步连接或同步认证阻塞计算线程的情况？](ku-round18-answers.md#q40)
- [Q41　数据库查询取消、连接重置、未知结果及租约淘汰分别由谁负责？](ku-round18-answers.md#q41)
- [Q42　原12项订单、连接池2和7、锁等待、会话污染及错误恢复是否保持通过？](ku-round18-answers.md#q42)
- [Q43　文件操作在取消、重绑和底层系统调用尚未退出时，是否始终保持正确的所有权和预算？](ku-round18-answers.md#q43)

### 六语言第三方库接入

- [Q44　C、C++、Rust、Go、Python、JavaScript 目前各使用什么通用接入方式？](ku-round18-answers.md#q44)
- [Q45　六种语言各自的首次安装、依赖分析、签名发现、代码生成和执行流程是什么？](ku-round18-answers.md#q45)
- [Q46　每种语言目前能够自动处理哪些类型和调用？](ku-round18-answers.md#q46)
- [Q47　哪些场景仍然需要模块选择、额外声明或者手工包装？分别说明必要性。](ku-round18-answers.md#q47)
- [Q48　产品源码是否存在按具体第三方库名称、符号、路径、版本或测试结果进行专属处理的逻辑？](ku-round18-answers.md#q48)
- [Q49　普通用户是否还必须了解 Open、Pack、Invoke、Child、Select 或其他 Ku 内部桥接接口？](ku-round18-answers.md#q49)
- [Q50　第三方库实际调用时，开发者是否必须手动编码 JSON 参数或者指定返回字段投影？](ku-round18-answers.md#q50)
- [Q51　开发者能否直接调用第三方对象的方法、读取属性和继续操作返回对象？](ku-round18-answers.md#q51)
- [Q52　外部对象是否可以正常跨函数返回、跨模块使用和保存在允许的聚合结构中？](ku-round18-answers.md#q52)
- [Q53　Ku 自己管理的对象引用和第三方库要求显式执行的业务关闭是如何区分的？](ku-round18-answers.md#q53)
- [Q54　复杂对象存在循环引用时是否仍需要完整序列化？](ku-round18-answers.md#q54)
- [Q55　在连续访问成员时发生多少次跨进程通信？哪些可以安全减少？](ku-round18-answers.md#q55)
- [Q56　JavaScript getter 和 Python descriptor 是否保持原始调用顺序及实际执行次数？](ku-round18-answers.md#q56)
- [Q57　JS Promise 能否通过现有 Ku await 自然等待？是否存在隐式改变原调用语义的情况？](ku-round18-answers.md#q57)
- [Q58　无法响应取消的第三方调用如何保留实际资源名额并防止重复执行？](ku-round18-answers.md#q58)
- [Q59　C 指针方向、缓冲长度、逃逸及释放责任分别如何获取？](ku-round18-answers.md#q59)
- [Q60　C++ 能否通过实际调用表达式解决重载、模板和内部对象连续访问？](ku-round18-answers.md#q60)
- [Q61　Rust 泛型方法、可变接收者和返回借用是否具备通用处理方式？](ku-round18-answers.md#q61)
- [Q62　Go 多返回值、error、panic、无符号数值及对象生命周期分别支持到什么程度？](ku-round18-answers.md#q62)
- [Q63　Python 包含 scripts 等标准目录的 wheel 能否安全安装？](ku-round18-answers.md#q63)
- [Q64　Node 默认模块状态、原生缓存及重新启动后的失效行为是否保持一致？](ku-round18-answers.md#q64)
- [Q65　六种语言分别能够支持哪些同步回调、异步回调、长期回调和跨线程回调？](ku-round18-answers.md#q65)
- [Q66　长期持有外部对象或回调是否存在悬空引用、永不释放或错误重入？](ku-round18-answers.md#q66)
- [Q67　Axios 原版真实业务是否全部通过？普通开发者实际需要编写的业务源码是什么？](ku-round18-answers.md#q67)
- [Q68　Axios 接入中有多少行是原库正常使用要求，有多少是 Ku 额外要求？](ku-round18-answers.md#q68)
- [Q69　使用 Pillow、Axios、itoa 和其他复杂库时，开发者是否仍需编写第二种语言的包装代码？](ku-round18-answers.md#q69)
- [Q70　历史18个库、第十七轮18个陌生库及本轮新增陌生库分别达到什么接入水平？](ku-round18-answers.md#q70)
- [Q71　本轮冻结产品后首次遇到陌生第三方库的严格自动成功率是多少？](ku-round18-answers.md#q71)
- [Q72　本轮通用修复前后，陌生库成功数量增加的原因分别是什么？](ku-round18-answers.md#q72)
- [Q73　如果今后新增1000个符合现有通用能力的第三方库，Ku 官方还需要增加哪些专用代码？](ku-round18-answers.md#q73)
- [Q74　独立开发者和独立 AI 是否能够依靠第三方库公开资料、Ku 文档及接口提示完成真实业务？](ku-round18-answers.md#q74)

### 跨语言性能与冷启动

- [Q75　六种语言各自的首次装载、符号解析、首次调用和热调用耗时是多少？](ku-round18-answers.md#q75)
- [Q76　第十七轮全新副本与同目录新进程之间的巨大差距主要来自哪些阶段？](ku-round18-answers.md#q76)
- [Q77　六语言冷首单是否已经使用本轮实际重新生成的 worker、桥及管理器？](ku-round18-answers.md#q77)
- [Q78　原始历史制品和本轮产品制品分别运行了哪些冷态验证？结果如何？](ku-round18-answers.md#q78)
- [Q79　六种语言的实际动态加载和初始化顺序是什么？哪些操作能够安全减少？](ku-round18-answers.md#q79)
- [Q80　本轮是否尝试过减少动态映像、直接绑定或按内容复用不可变组件？采用和拒绝各自的依据是什么？](ku-round18-answers.md#q80)
- [Q81　六库全新副本未经预检的真实首笔订单是否稳定守住原两秒截止？](ku-round18-answers.md#q81)
- [Q82　C22 所有有效首单分别耗时多少？是否仍有504或execution_unknown？](ku-round18-answers.md#q82)
- [Q83　满载恢复后是否存在自动重放、重复订单、错误入账和未知副作用？](ku-round18-answers.md#q83)
- [Q84　JavaScript 单次调用的跨进程耗时分别花在哪些部分？](ku-round18-answers.md#q84)
- [Q85　Python 和原生语言调用是否仍存在重复编码、字符串转换、装箱和不必要的动态查找？](ku-round18-answers.md#q85)
- [Q86　4 MiB 任意字节往返实际传输了多少字节，发生了多少次能够确认的复制？](ku-round18-answers.md#q86)
- [Q87　未使用任何第三方库的普通程序是否增加了额外启动、依赖、线程和运行时成本？](ku-round18-answers.md#q87)
- [Q88　带有外库分支但没有执行对应调用时，哪些成本仍然存在？](ku-round18-answers.md#q88)

### 历史性能、工具链与长期维护

- [Q89　本轮完整保留了哪些历史性能优化？分别由什么测试和源码证据证明？](ku-round18-answers.md#q89)
- [Q90　哪些性能指标实际退化？是否经过同一制品自身对照和多窗口交错测量？](ku-round18-answers.md#q90)
- [Q91　JSON 借用、整数优化、字符串、数组、HTTP 和数据库行视图是否保持已有能力？](ku-round18-answers.md#q91)
- [Q92　structured、nonpg、CPU Task 及其他历史不利样本是否已经定位？](ku-round18-answers.md#q92)
- [Q93　小程序修改后的构建时间为什么发生变化？是否可以继续减少实际重复工作？](ku-round18-answers.md#q93)
- [Q94　十万行项目编译时间、峰值内存和 LLVM 生成成本分别发生了什么变化？](ku-round18-answers.md#q94)
- [Q95　当前 SDK 是否能够从干净开发树及明确构建依赖独立重建？](ku-round18-answers.md#q95)
- [Q96　哪些固定运行时对象仍然依赖旧构建器、历史产物或手工提取？](ku-round18-answers.md#q96)
- [Q97　本轮新增、删除了多少产品代码、测试代码和生成代码？真正删除了多少重复决策？](ku-round18-answers.md#q97)
- [Q98　当前第三方依赖分别为哪些功能服务？是否存在可以安全删除的重复依赖？](ku-round18-answers.md#q98)
- [Q99　当前还有哪些能力在检查器、解释器、LLVM、独立 Task 或 HTTP 之间存在实际语义分歧？](ku-round18-answers.md#q99)
- [Q100　如果把当前源码交给一个完全不了解历史的开发者或 AI，新增普通标准库或接入陌生第三方库时，还需要了解哪些 Ku 底层内部细节？](ku-round18-answers.md#q100)
- [Q101　哪些本轮实验方案最终没有采用？分别给出失败数据、技术原因和保留原设计的理由。](ku-round18-answers.md#q101)
- [Q102　第十七轮11项PARTIAL及C22失败，在最终产品中分别处于什么状态？](ku-round18-answers.md#q102)
- [Q103　哪些遗留项属于已经确定的设计边界，哪些是真正尚未解决的产品缺陷，哪些仅缺少外部验证环境？](ku-round18-answers.md#q103)
- [Q104　如果本轮作为当前阶段的最后一轮，仍有哪些问题会直接阻止开发者使用 Ku 编写真实项目？](ku-round18-answers.md#q104)
