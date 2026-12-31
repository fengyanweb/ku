# Ku 第十七轮本地研发复核

本轮修复了独立异步 PG 入口、TLS 大记录的错误预算检查和多种外库接口识别问题。把 Task 使用的网络操作映射集中到同一份声明。短 TCP 服务在相同负载下的 CPU 成本回落。**整轮仍未全通过**。最明确的失败是六库冷副本首次报价超出既有两秒限额。下面各项保留原边界、测量身份与反例。

## 01–06 工作区、基线和制品

- 第十七轮使用独立本地工作树。最终研发提交 `2c0ae897ed0f`，产品提交 `cff96052ff4f`。两个身份分别用于核对技术资料和可执行制品。
- 起点为十六轮完整树 `5dc533b9a4f2`，包含产品 `a1c43b2cf1a8` 之后的测试和资料。对照工具链为相邻十六轮树下的 `target/r16/ship16d`，CLI 0c47fcc24397、整包 89df860b8ec1。
- 研发产品提交 `cff96052ff4f`。`target/r17/ship17d/` 为独立、可直接调用的 macOS ARM64 研发版。版本保留 0.0.22，默认 LLVM，解释器保留。不作为普通发行包。研发目录中清单计量从 250075256 到 250820768 字节。
- CLI SHA-256 `66758767eac81f85da38cc0abdc71abe13866cd0e9049c49718821675ddc78a5`。整包 bundle `87e6197bf100672e504af7f2089998ed7bcb6b452daeb8eb0bf846839fb2fca0`。
- libku.rlib SHA-256 `94755be04bf0fe8f36981273f388dd53b3e5ac398b66395e322e756e02b59608`。18 个固定对象按文件名排序的紧凑 JSON 摘要 `ca164fcd72e907430e5dec4429676d8d3c528215d2a3727079a3d2f8cae5ce09`。各文件记录见 `id-ship17d.json` 和套件中的 `RELEASE.json`、`ku-runtime.json`、`ku-runtime-deps.json`。
- 后文相对证据路径从 `target/r17` 计算。中间结果按存档候选区分。原测试脚本文件名中的 D 不表示工具链，须读 CLI 摘要。

| 候选 | 产品快照 | CLI | bundle |
|---|---|---|---|
| A | aff6062cf750 | 69aa2be0bb87 | 4b2605ad90ec |
| B | 16ef43eeb299 | 75e9e60a53bf | 4bea67384f35 |
| C | d9d7c77b300b | d74ca16741a3 | 825b7e15adea |
| D | cff96052ff4f | 66758767eac8 | 87e6197bf100 |

## 07–10 产品修改、去重和依赖

按 `5dc533b9` 至 `cff96052` 的提交和变更统计核对产品期的 115 个文件。其后的提交仅补证据工具和资料。没有切换编译器、引入全局 GC、放宽工作线程数或把旧 C 生成器作为后备。

| 范围 | 源码和检查点 | 改变与界限 |
|---|---|---|
| 公共操作 | net_ops（`src/stdlib/net_ops.rs:89`）、Task 适配（`src/backend/llvm/task/child/tcp.rs:15`）、完整性检查（`tools/llvm-task8/net_contract.py`） | 名称、参数、结果、等待、移交和 ABI 同源。四个消费点合计减少 37 行，定义端净增 69 行。6 个错误副本均拒绝，未宣称完全消除 Task 语句降级。 |
| Task 状态与内存 | 活跃性（`src/ir/task.rs:4335`）、复用（`tools/llvm-task8/recycle.inc`）、独立等待（`tools/llvm-task8/worker_call.inc`） | 复用退租后的一块小帧，按原预算计费。独立 PG 和可证明安全的 I/O 调用使用受限工作池。异步等待与同步路径分开。 |
| 网络 | 服务登记（`tools/llvm-server5/wait_direct.inc`）、恢复（`tools/llvm-server5/wait_turn.inc`）、Rust 解析（`src/stdlib/http_client_engine.rs`）、Darwin 解析（`tools/llvm-server5/dns.inc`） | 独占 TCP 减少跨队列往返。合并在途 DNS，独立取消。解析实现仍分流。没有让等待变成忙轮询。 |
| TLS 与移交 | TLS（`tools/llvm-task8/secure_step.inc`）、服务等待（`tools/llvm-server5/wait_secure.inc`）、接管（`src/runtime/interpreter/http_io/upgrade.rs`） | 使用既有 rustls 与预算。专用同步监听器可转移连接和预读前缀。普通路由、TLS 移交、独立 LLVM listener 未支持。 |
| 外库 | C/C++（`src/interop/native/signatures.rs`）、按调用探测（`src/interop/native/demand.rs`）、多语言生成器（`src/interop/provider_prepare.py`）、对象（`src/interop/objects.ku`）、Promise（`src/interop/promise_host.mjs`） | 使用实际调用和工具链信息，保留原对象及接收者，按需投影。C 字符指针仍需证明借用，Go uint64 两端检查。 |
| 开发工具 | 命令帮助（`src/cli_contract.rs`）、补全（`editors/vscode-ku/src/completionModel.ts`）、元信息（`editors/vscode-ku/src/metadataModel.ts`）、[使用方法](ku-round17-use.md) | 提供方法、参数、作用域和错误边界说明，隔离宿主验证。动态外部对象的全部签名仍不能只靠本地索引得知。 |

研究参考包括 [Rust 协程转换](https://doc.rust-lang.org/nightly/nightly-rustc/rustc_mir_transform/coroutine/index.html)、[Go 操作生成器](https://go.dev/src/cmd/compile/internal/ssa/_gen/main.go)、[netpoll](https://go.dev/src/runtime/netpoll.go)、[解析合并](https://go.dev/src/net/lookup.go)、[Tokio 就绪管理](https://docs.rs/tokio/latest/src/tokio/runtime/io/scheduled_io.rs.html)和 [Clang 编译数据库](https://clang.llvm.org/docs/JSONCompilationDatabase.html)。借鉴操作表、活跃性、归属和代次校验、按实际输入探测的方法。未复制这些项目的实现到 Ku。既有 LICENSE、NOTICE、THIRD_PARTY 和锁文件保留，未将实库验收材料和第三方源码加入产品依赖。

## 11–18 实际成果与限制

- [综合验收 R01–R36](ku-round17-acceptance.md) 25 PASS、11 PARTIAL。[并发验收 C01–C36](ku-round17-concurrency.md) 35 PASS、1 FAIL。两表有交叉，不合并计分。每项以写明的程序、版本和条件为限。
- [独立 PG](ku-round17-pg.md) 从只通过检查恢复为原三入口共 12/12，包含真实查询和资源归还。[TLS](ku-round17-tls.md) 和普通 TCP、文件及库端取消已在 D 独立复核。正式产品无需数据库结构变更。
- [六语言外库](ku-round17-interop.md) 在 D 同一身份下，历史 18/18 中 12 自动、3 选模块、3 补声明。另 18 个冻结陌生目标为 10 自动、2 选模块、2 补声明、4 未通过。真实 Axios 原包安装后执行 GET、POST、嵌套字段、并行、错误、超时、取消和恢复，两端各核对实际源站。24 个验收要求和 24 条源站请求分开记录。
- [三代短 TCP](ku-round17-short-tcp.md) 的 A、B、C、D 对应可执行文件一致。该窗口相对第十六轮每请求 CPU 降 7.47%，离第十五轮仍高约 0.565%。[性能保护](ku-round17-performance.md) 含配对计数、整机换出、九程序机器码差异和不利样本，不宣称全面无退化。
- [恢复订单](ku-round17-order.md) 和[冷装载试验](ku-round17-cold-bind.md) 记录 D 两个超时。保持两秒、满额拒绝、结果未知不重放。进程与会话归零。不能用准备后的结果抵销冷态失败。

### 新增功能的实际修改代价

验证工程（`tools/ku-round17/composition.py`）先固定已有原语，再编写调用。下列每项对编译器、标准库、后端的额外产品文件数均为零。它们共用三个 Ku 文件和一个真实服务示例，不按行数虚增独立项目数。

| 功能 | 新消费代码 | 对应观察 |
|---|---|---|
| 集合 | series.ku（`tools/ku-round17/composition/series.ku`） | 上升累计 18，借用后原长度 4 |
| 字符串 | main.ku（`tools/ku-round17/composition/main.ku`） | trim、split、join 后三个中文城市 |
| 可失败同步 | series.ku | Climb 返回 int!，调用端传播错误。空数组时三入口退出码 1，均输出 empty series。 |
| 真实网络等待 | confirm.ku（`tools/ku-round17/composition/confirm.ku`） | 对端延迟回执 Y |
| 跨模块 | main.ku 和 series.ku | 导入 Climb |
| 闭包与函数值 | main.ku 和 series.ku | 将 scale 传给 normalize |
| 跨等待资源 | confirm.ku | 等待两侧完整接收同一 nonce |
| 外部异步 | server.ku（`tools/ku-round17/axios/server.ku`） | 通用 Promise 支持落地后用 await Invoke，无按 Axios 名称分支。该项为集成用例，早于最后两项组合测试冻结。 |

真实底层能力仍有改动成本。十六轮 remote_addr 和 local_addr 涉及 12 个产品文件。本轮可以复用已有槽形和适配器，不代表新的系统接口只改一个表项。专用监听器的增量、候选未支持的组合和具体行号见[第 8–13 题](ku-round17-answers-AB.md#q8)。

## 19 技术问题索引

| 题号 | 主题 | 对应报告 |
|---|---|---|
| 1–15 | 公共语义、操作声明和状态机 | [编译器](ku-round17-answers-AB.md#q1) |
| 16–35 | 执行核心、分配、轮询、取消和 FD | [运行时](ku-round17-answers-AB.md#q16) |
| 36–40 | 短 TCP 成本与事件登记 | [三代测量](ku-round17-short-tcp.md#q36) |
| 41–52 | 混合服务、DNS、TLS 和协议接管 | [网络](ku-round17-answers-C.md#q41) |
| 53–85 | 六种语言、对象、声明和回调 | [外部调用](ku-round17-answers-DE.md#q53) |
| 86–100 | 宿主开销、传输、冷态和恢复 | [开销与恢复](ku-round17-answers-DE.md#q86) |
| 101–120 | 性能、依赖、重复实现及自举 | [维护](ku-round17-answers-F.md#q101) |

## 20 尚未闭合的边界

1. C22 在相同文件下仍观察到 504，原冻结 worker 的按需装载不能靠改 CLI 或调整统计起点解决。对已提交业务不重试。C28 在 Darwin LLVM 和 Rust 服务中均有受控同轮证据。自然发生的频率没有测量。
2. 普通 IR 未能自动生成全部异步状态机。独立 Task 的块、失败路径和部分参数仍单独降级。Rust、LLVM 独立入口与 HTTP 的恢复载体和队列并未物理合并。跨操作复用事件兴趣、DNS 多地址竞速、TLS 服务端和任意路由移交均有边界。
3. tinyexpr 的可写输出指针、tinyobjloader 的嵌套对象访问和 itoa 的泛型实例方法仍不能安全自动绑定。XlsxWriter 冻结发行版已撤回，另一版含脚本布局也被拒绝。原任务没有通过换库、改函数或绕过安装规则抹去失败。
4. 仍缺任意回调跨语言重入时的完整生命周期证明、所有任务共用的一致资源上界和从干净检出独立生成全部固定 SDK 对象的证据。局部帧复用、六个缺项反例和 150 个声明对照并不覆盖所有原语。
5. `platform15/last17d/cross/platform/result.json` 中 Linux GNU 和 Windows GNU 已交叉链接，未在目标系统运行。Windows MSVC 只有目标文件，缺 msvcrt、vcruntime、ucrt、kernel32、legacy_stdio_definitions 导入库。WASM 是 Node 上的实际模块测试。研发工具链本身仅做了 macOS ARM64 本机独立安装运行。
6. D 的四项默认忽略测试已各自明确启用后验证。此前其他候选的弱项仍保留原始结果。检测发现空数组触发的业务失败在解释器含源码位置，而 LLVM 输出核心消息，符合 R35 的部分通过状态。

## 21–23 复现、证据和回退

内部使用本地 Python 复读原始记录。先按[独立使用说明](ku-round17-use.md)实际运行 Ku。复核时还在内存副本中分别修改帧回收数、消毒器状态、预算诊断、冷报价结果、缓存状态、窗口数、输入摘要和 CLI 身份，八组均被拒绝。单独改变一臂的行序不改变配对结果。收据为 `verify_negatives.json`。下列复核仅涉及读取资料。`--strict` 另要求全部矩阵通过，现有结果应返回 1。JSON 校验工具检查的是证据内部一致性，不应将其普通退出码当作发布资格。

通过 `tools/ku-round17/readback17.py` 校验制品、矩阵和问答。`check_network.py` 独立复算 D 的传输与等待结果，`paired_summary.py` 对照十六轮的实际安装身份，最后核对产品提交和资料提交间的文件范围。证据复读退出码 0，严格验收退出码 1。

组合及移交案例使用回环临时端口。六语言、数据库和对照测量的条件见各专项。复验使用新目录，保留已有原始结果。

在临时目录内隔离主目录、缓存与 Ku 配置，使用同一 D 工具链执行 `tools/ku-round17/composition.py` 和 `tools/ku-round17/upgrade.py` 对应的组合与协议移交验证。

`target/r17/VERIFIED.json` 汇总本机最终复核。`D/results` 是阶段退出情况，`D/status` 是子项入口，`D/empty` 记录 Climb 的空输入反例，`windowsD.json` 按 CLI 身份合并配对。`D/foreign` 为本轮对照，`foreign` 保留独立冷副本。`pgwork`、`tcpwork`、`interopwork` 中保留专项原始收据。`libD17`、`opt*D.log`、`cliD17`、`fmtD17`、`headerLint` 和 `*End` 分别保存测试和工具检查输出。无须把这些本机材料提交到远端。

套件为本机独立研究目录。`release`、`assemble` 使用 Rust 1.99.1、锁定依赖、llvm-native，单任务构建，`pins` 固定组件。`cargoD.jsonl` 和 `testkitD` 对应 D。依赖历史输入见[第 112、113 题](ku-round17-answers-F.md#q112)。没有覆盖日常路径或编辑器，不需迁移、重启、上传、安装正式 VSIX 或部署官网。退出子 shell 恢复原环境。显式对照前代时使用十六轮独立套件中的 CLI。
