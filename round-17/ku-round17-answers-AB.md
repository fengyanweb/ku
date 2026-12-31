# 公共语义、调度与生命周期 · 第 1–35 题

文件行号按 `16ef43ee`。路径不带前缀的原始收据在工作树的 `target/r17/`。A 是中途实装，B 是后续实装，二者的 CLI 不互换。下文把真正运行的操作、源码上的可能性和未测项目分开。

## 从调用到恢复

### Q1

**第十七轮最终还存在几套能够独立决定语言语义的执行路径？**

目前有三条仍能单独决定可执行性的主要路径。解释器直接求值（`src/runtime/interpreter.rs:1814 eval_std_method_call`），普通 LLVM 走 `src/ir/mod.rs:476 lower_program`，独立 Task 走 `src/ir/task_lower.rs:517 lower_program_with_sync`。混合 HTTP 另有 `src/ir/mod.rs:492 lower_mixed_http_setup` 和服务挂起选择。语言检查通过仍不保证三者等价。

### Q2

**哪些重复实现已经真正删除？**

`3ee60d28` 删除网络方法到 Task 操作的重复枚举匹配、按名字手选输入槽和结果槽、后端手选网络符号和编号的分支。`src/stdlib/net_ops.rs:89–180` 同时生成名称、形状、效果、移动规则、Task 枚举和 ABI。`src/backend/llvm/task/child/tcp.rs:15,51` 改为调用同一 `net_abi`。对应提交 `3ee60d28` 的产品改动可供内部核对。

### Q3

**哪些只是增加了公共包装？**

`tools/llvm-task8/net_contract.py:9,57` 对生成源和编译时原型进行检查，不能据此说底层 C 和 Rust 只有一份实现。`src/backend/llvm/owned/suspend.rs:85` 仍对两个 TLS 专用符号适配，解释器仍自己管理句柄。

### Q4

**Task 是否仍然需要独立识别普通表达式？**

仍需识别。`task_lower.rs:3759 blocking_net_connect` 仍解构配置对象，`4566 lower_block`、`4947 lower_try` 仍降级语句和错误出口。函数值、聚合体、控制流没有全部迁离 AST。

### Q5

**Task 能否由公共 IR 自动转换？**

只能部分自动派生。普通 IR 与 Task 能共用操作身份。已有 Task 图经过 `src/ir/task.rs:4154 edge_states`、`4259 initialized_states`、`4335 live_states`、`5691 verify_and_plan_with_layouts` 得到跨边初始化、活跃槽和帧计划。生成 Task 图本身仍需独立 lowering。不能将现状称为普通 IR 全自动协程转换。

### Q6

**哪些转换算法实际借鉴了 Rust？**

参考 [Rust coroutine](https://doc.rust-lang.org/nightly/nightly-rustc/rustc_mir_transform/coroutine/index.html) 对挂起的切分、恢复时有效局部值及析构责任。Ku 既有图分析保留，本轮实际引入的是把等待、值归属及恢复 ABI 集中到操作声明，再在生成阶段检查移交。未移植 rustc，也未新增 Rust 运行依赖。

### Q7

**哪些原有实现优于参考实现？**

未做同语义的 Rust 编译器整体优劣比较。Ku 已有普通标量直降、同步不建 Task 帧、固定资源上界有本地保留价值。`comparisonD.jsonl` 中迁移版 hello/input 的镜像相同，不能用它推论所有程序优于参考项目。

### Q8

**新增普通语言功能还需要修改多少处？**

仅组合已有功能，`tools/ku-round17/composition/{main,series}.ku` 的上升累计、字符串整理、借用、失败返回、函数参数及跨模块调用需要 0 个产品文件。新底层原语没有这个保证。专用 HTTP 移交实际影响检查器、解释器入口、监听器、HTTP 解析和接管、网络与端点、值层共 8 个 Rust 文件，另改帮助及编辑器。对应提交 `03982c6b`。

### Q9

**新增网络等待操作还需要修改多少处？**

`composition/confirm.ku` 以现有 TCP 原语完成跨等待的回执核对，产品改动 0。第十六轮两种地址原语涉及 12 个产品文件。本轮 `net_ops.rs:131–152` 可从一行声明派生已有适配器的新映射，但全新等待仍需传输实现、恢复、错误和回收。没有复作一个等价地址原语的前后实验，不能报成 12 变 1。

### Q10

**新增第三方调用类型还需要修改多少处？**

组合已安装的 Axios 业务不需要为库名写编译器分支。新增桥类型的成本随 ABI 改变，例 `86789b4e` 影响 C++ 消费处、按需探测、签名 3 处。`dd481cb1` 的 Rust 签名及目标过滤另有提供方改动。跨进程新类型还需编码与清理，不能按库数线性外推。

### Q11

**是否仍存在 check 通过、run 或 build 拒绝的合法组合？**

有。`tools/ku-round17/upgrade.ku` 的 `app.bind` 仍仅限本地解释器，`upgradeF2.jsonl` 记录离线检查通过、实跑成功和 LLVM 明确拒绝。移交后复用监听器报 E0901。此项不计三入口通过。不存在失败后隐式切换。

### Q12

**编译器构建时能够发现哪些遗漏？**

`negative6.log` 保存未删改对象以及六个破坏副本的诊断。缺 Task 映射、缺 k_child_endpoint 实现、重复 ID、等待效果缺失、移动资源回收缺失由生成检查拒绝，故意错签名由 clang 静态断言拒绝。验证发生在固定适配器生产时，重用已制成 SDK 的普通应用编译不会重新运行这一步。

### Q13

**哪些地方仍然只能靠人工检查？**

仍需链接或实跑确认符号指向的实现是否正确、部分写入后进度、迟到结果、解构借用与取消的语义。例如声明完整也不能检出 `scan.inc` 对 532000 字节误用元素数上限，只有传输对端和哈希能给出证据。

### Q14

**公共语义分析增加了多少编译时间和内存？**

未单独隔离公共语义的增量。可复核 `tools/ku-round11/paired.py` 的前端样本及 `tools/ku-round10/window.py` 的整次编译，不把编译器总 RSS 或两次 cargo 构建相减归给某一遍。

### Q15

**未来自举时哪些逻辑可以直接复用？**

可重用操作 ID 与 ABI、Task 活跃性和初始化规则、布局验证的输入输出契约、固定对象及差分输入。自举编译器尚不能直接执行 Rust 中的 `verify_and_plan_with_layouts`。需要独立的读取器或等价生产者。运行库实现语言与是否恢复旧 C 生成后端是两个独立决策。

## 运行时及调度

### Q16

**解释器和 LLVM 现在分别使用哪些调度实现？**

`src/runtime/task.rs:2841–3087` 管理 Rust 计算、阻塞线程和事件通知。`task/local_driver.rs:345,385,415` 取帮助、认领及推进。LLVM 独立 Task 使用 `tools/llvm-task8/produce.py` 生成的私有 driver，HTTP 走 `tools/llvm-server5/{worker,event_worker,suspend}.py` 与 `src/backend/c_http_runtime.c`。普通同步不建协程队列。

### Q17

**哪些调度逻辑实际共享同一份源码？**

LLVM 的 HTTP、网络和独立适配器之间共享一部分固定源片段，`tools/llvm-task8/recycle.py` 用于私有 driver，`wait_frame.inc` 用于服务挂起。Rust 解释与 LLVM 的调度队列和任务对象并未共享源码。共同操作声明与共同 ABI 不能计算作共享队列。

### Q18

**HTTP 和独立 Task 为什么仍需不同的部分？**

HTTP 要维护监听器、读半包、写背压、连接额度及路由退出，独立 Task 要维护父子结果领取、任务树和局部帧。`src/runtime/interpreter/http_io.rs:1929` 的连接状态不能代替 `src/ir/task.rs:768` 的任务帧。

### Q19

**有多少套任务状态转换实现？**

按主执行族有 Rust Task、LLVM 独立 Task、LLVM 服务等待三种主要状态推进，另有 HTTP 连接和外部宿主自己的生命周期。按源码函数或状态枚举计会有更多，不能以三者数量代表所有队列数。

### Q20

**是否能够继续合并？**

可继续共用等待描述、就绪原因、取消优先级和代次核验。保留 Rust 值恢复和 LLVM 有类型帧的各自入口。将每个直接算术调用都包装成可轮询任务会改变已保护的同步程序。

### Q21

**当前任务创建需要多少次分配？**

一个逻辑任务并不对应恒定的一次堆分配。`tools/llvm-task8/recycle.py` 将新申请与同大小空闲区命中分开。命中时本次实例底层分配为 0，未命中需申请实例，参数、外部资源和结果另外计。未对全进程所有分配器作统一计数。

### Q22

**立即完成的异步函数是否仍然分配完整任务帧？**

可在专用直接路径完成的等待不必真正停放。但通过通用 driver 提交时仍需有初始化和可取消的实例，不能说所有立即完成的函数均已消除整帧。

### Q23

**serial100 实际发生多少次分配与释放？**

`frameB.log` 中 serial100 实际逻辑创建/销毁 101/101，实例底层分配/释放 3/3，复用 98，挂起/恢复 100/100，最终 live、reserved、timers 都为零。原先底层 101 次。计数限实例块，未声称 100 次子调用全进程共分配 3 次。

### Q24

**等待过程中是否仍占用计算线程？**

已停入服务网络槽的请求交还计算 worker。`tcpwork/extra-pressure/ordinary/run.json` 中各组 8 个 parked、0 running 时健康请求仍完成。DNS、外库同步工作、未走此路径的阻塞读仍可能占线程。不能从峰值并发反推线程数。

### Q25

**是否仍存在无效 poll？**

未消除全部 poll。`src/runtime/task/await_ticket.rs:556,910` 仍有票据推进，解释器 HTTP 有限时等候，专用单连接升级也要在取消检查间隙等待。短 TCP 直接登记样本 worker 空探测为 0，不等价于系统全程零轮询。

### Q26

**网络事件到任务恢复经过多少次队列和唤醒？**

`tools/llvm-server5/wait_frame.inc:138` 先发布等待槽，`wait_direct.inc:19` 将单方向事件登记到 owner，命中时 `src/backend/c_http_runtime.c:4450` 按代次归还就绪队列，再由 worker 承接。短 TCP 每请求两次挂起恢复、两次直接登记，省去两次额外唤醒。调度器总唤醒不等于登记次数。

### Q27

**任务被重复通知时是否会重复入队？**

`wait_direct.inc` 与事件回调检查槽、操作代次、方向及已登记状态。第一次领取即转态，旧通知不能重复领取相同作业。Rust 路径另有 `local_driver.rs:385 claim`。见 `tcpwork/extra-collision/sanitize.log`。

### Q28

**取消和完成同时发生时由谁决定最终状态？**

完成不是直接覆盖取消结果。LLVM 同批次取消、截止及可读碰撞的两种顺序都只交付取消，无取消则交付超时。D 另在真实 LLVM HTTP 的两次受控周期观察到读就绪、已过截止及同轮断开。分派前未标记取消，截止先赢。Rust 的整服务中，HTTP 断开经转发，Task 同次轮询收到唤醒与数据，此时读截止已过，取消已标记，任务只结束一次，详见[并发判定](ku-round17-concurrency.md)。

### Q29

**如何防止迟到结果进入复用槽位？**

网络通知编码槽号和单调代次，同时核对 FD、方向和作业。帧复用只发生在旧租约、载荷和等待关系解除之后。`tools/llvm-task8/recycle.py` 复用内存块，不复用任务身份。相同 FD 迟到通知不能成为新请求结果。

### Q30

**当前哪些结构仍需全量扫描？**

独立事件的后备等待表、超时或取消扫描、Rust 传输的兴趣集合仍有遍历。`src/runtime/interpreter/http_io.rs:1117–1175` 会建立兴趣列表。按槽投递的直接事件并没有消除全部线性工作。

### Q31

**是否存在锁竞争热点？**

队列锁与跨线程交接仍是候选热点。短 TCP 插桩从每请求约 54.4 次到 35.4 次锁操作。未单独量到每次持锁与阻塞时长，不能把 CPU 全差额归给锁。

### Q32

**是否存在等待大量任务导致线性成本增长？**

仍有按活动项/容量增长的成本，尤其是兴趣重建与清理。独立单方向事件命中去掉常规逐项匹配；没有外推成整套调度均为常数成本。

### Q33

**当前资源池会不会无限保留峰值容量？**

私有 driver 最多留一个符合条件的小块，按字节计费，申请冲突先逐出，最后一个在用任务退休即释放。`tools/llvm-task8/recycle.inc:4–15`。其他池有各自上界；分配器保留 RSS 不等于泄漏或仍持有业务对象。

### Q34

**真实过载后能否回到原始资源水平？**

`tcpwork/extra-pressure/events/report.json` 的 128 活动、8 排队、再拒绝后 LLVM FD 10→274→10，等待与恢复均 290。Rust FD 6→286→22，保留差值，不能写作都回到启动瞬间。独立 PG 暂时库退出和 Task 字节归零分别核对，见并发矩阵。

### Q35

**哪些改进来自 Go 或 Rust 的实际实现？**

[Go netpoll](https://go.dev/src/runtime/netpoll.go) 的描述符与操作身份区分、[Go DNS](https://go.dev/src/net/lookup.go) 的在途合并、[Rust 协程](https://doc.rust-lang.org/nightly/nightly-rustc/rustc_mir_transform/coroutine/index.html) 的有效局部值和清理边界是参考。具体落点为 `wait_direct.inc`、`src/stdlib/http_client_engine.rs:275,299`、`tools/llvm-server5/dns.inc` 与 Task 操作表。保留原 Ku 调度器，没有移入其他语言的 runtime。
