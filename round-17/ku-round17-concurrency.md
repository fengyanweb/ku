# 第十七轮并发验收

上轮矩阵（历史文件 `docs/ku-round16-concurrency.md`）的 36 项逐行保留。历史列仅为上轮结论。本轮 A 指本机 Darwin arm64 的 ship17a，CLI 69aa2be0bb87，SDK 4b2605ad90ec。文件名中的 D 来自本轮复测脚本，实际身份取自对应报告。未附其他标记的实测都对应 A。两种入口按 Rust 解释器、LLVM Release 排列。有限并发窗口不代表长稳、容量或其他操作系统表现。

## 证据位置

以下路径相对 `target/r17/`。可从 JSON 的请求身份、实测时间戳、下游屏障、进程信息和任务计数交叉核对。脚本退出码只用于定位收据。

* O 为 `obsD/{timer,timer-sync,timer-obs,node,pair-obs}-{rust,llvm}.json` 和 `obsD/inputs.json`。模块使用的管理进程 6bc659c04d44。
* W 为 `child/waveD/report.json`。M 为 `child/mixD/{1,2}/report.json`。P 为 `pgbarD/run.json`，临时 PostgreSQL 17.11。W 与 M 是 LLVM 实际服务。
* F 为 `foreign/coldA.json` 的原始冷启动，保留请求耗时、宿主 PID、订单与回收记录。冷热分列，超时后不重放结果未知的请求。
* H 为 `activityD/report.json`。E 为 `tcpwork/extra-pressure/events/report.json`。T 为强制挂起的 `tcp/barrierD/run.json`。N 为默认入口 `tcpwork/extra-pressure/ordinary/run.json`。S 为 `tcpwork/extra-pressure/stream/report.json`。详见[短 TCP 报告](ku-round17-short-tcp.md)。
* PASS 只指该行列明的入口和既有验收范围。PARTIAL 保留尚缺环节。FAIL 表示已实测不满足。NOT RUN 表示本轮尚无对应业务的有效收据。

## C01–C36

| 项 | 上轮 | 本轮 | 本轮状态依据 |
|---|---|---|---|
| C01 | PASS | PASS | O timer。每端 100 个 50 ms Timer 均实际重叠，最晚开始至最早结束分别有 49 / 49 ms。 |
| C02 | PASS | PASS | O node。注入前宿主已见 100 个 Promise 在等，首批每端 100 个独立序号、结果均 51681。 |
| C03 | PASS | PASS | O timer、node 各端各批均 100/100 响应 200，新连接提交时间不能单独证明等待，另见 C01、C02。 |
| C04 | PASS | PASS | O timer-sync。同步健康请求 0.684 / 0.516 ms，返回比最早一次慢请求结束早约 39.4 / 40.6 ms。 |
| C05 | PASS | PASS | O timer。异步健康请求 1.874 / 0.496 ms，早约 39.7 / 39.0 ms。 |
| C06 | PASS | PASS | O timer-obs 两端均从已确认活动 100 到 101，计时区间共同重叠 40 ms。node 新慢请求在宿主的实际重叠均为 101。 |
| C07 | PASS | PASS | W pair。放行前同一根下 A0 和 B0 均已抵达，3 个活动任务、1 条等待边，放行后得到 200 A0B0。O pair-obs 两端均观察到 3 个活动任务，最终为 11、21。Rust 只验证后者。 |
| C08 | PASS | PASS | W nested。放行前见 3 个嵌套下游、4 个活动任务。放行后得到 200 A0B0C0。 |
| C09 | PASS | PASS | W multi 的 4 个根同时保留 12 个下游，活动 16。M 两配置各 3 批，每批 8 根 × 3 个下游，活动 32，每配置完成 96 个任务。 |
| C10 | PASS | PASS | H 和 E 都看到了 128 个实际读等待对端。T 与 N 分别有 8 个停放，0 个执行或阻塞，第九次计算在放行前用时 305.166 / 342.541 µs。 |
| C11 | PASS | PASS | T 与 N 分别有 8 个写背压停放，0 个执行或阻塞，第九次计算在放行前用时 213.584 / 295.167 µs。 |
| C12 | PASS | PASS | S 两端 4 MiB TCP 数据在 8 个位置暂停读取并新建健康请求。首次响应返回时长写尚未完成，末尾完整长度与 SHA-256 一致。 |
| C13 | PASS | PASS | W、M 同时保留多条出站 HTTP。N 的 8 个下游 HTTP 停放时，第九次计算 432.542 µs 返回。 |
| C14 | PASS | PASS | P 两次各 8 个请求，库内实际锁等待分别 2、7，等于连接池槽上限。 |
| C15 | PASS | PASS | P 两次控制面均为 8 停放、0 执行、0 阻塞。放行后 8 个请求均 uid=2，后续查询也返回 uid=2，两次退出 0。 |
| C16 | PASS | PASS | P 两个池的第九个计算请求在解锁前得到 6955，分别 325.166 / 283.042 µs。 |
| C17 | PASS | PASS | B 和 C 均实测 3125 次让出，定时器分别在第 66、118 次获执行。D 的 instrument.log 在第 163 次获执行。见 B、C/instrument.log 和 B/frames.jsonl。未推断最坏墙钟。 |
| C18 | PASS | PASS | M 未放行的 24 个下游间，按批各穿插 6 个 10000 次运算与 6 个健康请求。6 批计算 525.875–829.792 µs，健康 171.084–459.959 µs，核对结果。 |
| C19 | PASS | PASS | F 两次重叠快照均见 4 个同步慢调用，额外调用均 429，原四项完成。 |
| C20 | PASS | PASS | F 两次均见 128 个 Promise 在途，额外调用均 429，原 128 项完成。 |
| C21 | PASS | PASS | F 满载期间普通、短请求、Timer、临时 PG 均 200，报价 503 worker_busy，132 个原调用均 200。 |
| C22 | FAIL | FAIL | A、D 有超时。C 新副本三次 200。D 有跟踪的三次两次 200、一次 504，关闭跟踪亦 504。已提交的结果未知，不重放。详见下文。 |
| C23 | PASS | PASS | F 原 Node 进程序号 130，返回 51681 用时 3.836 ms。独立新订单 1970.226 ms 后 200，总额 1408，逐步骤副作用检查通过。 |
| C24 | PASS | PASS | W disconnect 的两个下游到达时断开。H 和 E 两端均核对断开与响应竞争及后续回收。 |
| C25 | PASS | PASS | W /early 返回 200 early，/replace 返回 new:2:2。含断开等全窗共 4 个任务被取消，未清理任务 0。 |
| C26 | PASS | PASS | W /fail 子任务失败后父请求 500，随后 /early 仍正确。结束时 40 次提交、40 次结束、活动 0。 |
| C27 | PASS | PASS | W multi 和 M 都在整批下游齐到之后集中放行，按父请求核对每个子结果，无串值。没有推断所有 CPU 同时执行。 |
| C28 | PARTIAL | PASS | 实际服务保留 W 截止、16 个 wire 碰撞与 E 每端 6 次复用。Darwin K_DISPATCH 及 Rust select 的同轮竞争均有组件证据。D Darwin LLVM 整服务受控同轮两次通过。D Rust 整服务另核对客户端断开转发、取消唤醒与读就绪同轮、已到读截止。 |
| C29 | PASS | PASS | H 下游全部在等用时 19.583 / 17.165 ms。LLVM 满载时 128 活动、8 待准入（pending=8，queued=0），128 停放，执行和阻塞均 0。 |
| C30 | PASS | PASS | H 两端均实际得到额外 1 个 503，释放一个活动名额后 8 个健康请求依次完成，原 128 个慢请求逐项核对。 |
| C31 | PASS | PASS | `tcpwork/extra-final/fair.log` 的 LLVM 实际队列选出 48 个恢复、6 个慢任务、6 个新任务。慢调用满额仍接入新任务，M、H 实际业务均能推进。 |
| C32 | PASS | PASS | E 用实际服务 PID、连接端点和 FD 核对，7 / 11 号 FD 分别 6 次复用，后继等待自己的数据。内核事件延迟投递另测。 |
| C33 | PASS | PASS | E 的两次完整 FD 清单相等，LLVM 回到启动时 10 个，Rust 22 个含 9 对内部唤醒连接。F 无残留进程、临时库会话归零。未把进程信号退出当作资源析构证据。 |
| C34 | PASS | PASS | LLVM 的 H、E、S 都主动排空得到 200、退出 0。W、M 的活动和等待归零。Rust 此处验证了 SIGTERM 后监听关闭，没有验证主动排空。 |
| C35 | PARTIAL | PASS | 原始订单 12/12。C、D 未额外预检的混合业务按原脚本两入口各完成业务与并行，共八笔，剩余会话 0。B 另有准备态证据。 |
| C36 | PASS | PASS | B、D 的 foreign/wireD2/receipt.json 两入口业务和并行四格通过，实收 10 帧、入账 8 笔，含重复键拒绝，保留显式准备前提。 |

## 附加核验及边界

* O 的 100 个首批 Promise 和新增 1 个在宿主真实重叠。注入后两端活动任务分别 202 和 101，运行中阻塞作业均为 0。任务计数口径不同，不能把 202 当成 202 个业务请求。O 的信号退出记录无残余子进程。
* `tcpwork/extra-pilot/connect/report.json` 实见 SYN_SENT 期间两端都处理了健康请求，截止后新连接成功。`child/endD/report.json` 另见 UDP 与 TCP accept 同时停放 2 个，普通请求之后分别得到 sent 和 K，读超时给出 read_timeout，断开后累计停放与恢复均为 4。
* `tcpwork/extra-collision/sanitize.log` 对 Darwin 服务源码（`tools/ku-round17/direct_tcp.c`）施加实际可读事件、真实单调时钟操作截止和取消。取消先于写、晚于取事件两种次序，均在同一次 K_DISPATCH 只交付一次取消。去掉取消，则同次交付一次超时。另测同号 FD 重开后延迟交付上个 socket 的事件，不唤醒后继。使用 ASan 和 UBSan。独立单元能控制调度轮边界，未声称生产环境的两次网络传输物理同时发生。
* `rebind-d.json` 17 组成功，包括已移动、已消费、原变量在右侧、新值构造失败与所有者保留。`pgwork/waits-shipA.jsonl` 的文件值、退出及取消三入口共 9 项。DNS 原生组件的 `dns-native.log` 记录 3 个等待者共用 1 次系统解析，其中 1 个超时，其余 2 个成功，下一次重新查询。
* `pgwork/tls-shipA.jsonl` 保留了 records 在 LLVM dev、release 的失败。不能把另外的握手、证书或取消样例计作这两项通过。

## 后续复核与判定范围

矩阵按各行原条件统计 35 PASS、1 FAIL。A 的现场记录保留。B 是 `ship17b`，C 是 `ship17c`。后续外部声明修订不追溯替换已测进程的身份。下列数据以 check_network.py（`tools/ku-round17/check_network.py`）独立解析的 `pgwork/check_network.json`、[订单报告](ku-round17-order.md)和本轮冷收据为准。

| C 的现场记录 | Rust 解释器 | LLVM |
|---|---:|---:|
| 100 Timer 最小共同等待区间 ms | 50 | 49 |
| 100+1 Timer 共同等待 ms | 40 | 39 |
| 期间健康请求 ms | 0.852 | 0.524 |
| 100 Promise 共同等待 ms | 36 | 38 |
| 加入新等待后 101 Promise 共同等待 ms | 35 | 37 |
| 期间健康请求 ms | 2.338 | 0.800 |
| 双子任务请求 ms | 53.032 | 51.546 |

验证的是所有等待区间的交集以及健康请求实际开始、完成的位置。时钟精度只支持表中的粒度。C 的私库 2/7 个槽被阻塞时第九请求分别在 15.411 / 0.361 ms 内返回，都早于屏障放行。另有两次取消和 36 次挂起与恢复配平。B 的 TLS 31 例、普通 TCP 7 例、文件 9 例、独立 PG 3 例逐项验证。A 早期 TLS 大记录失败的修复见 [TLS](ku-round17-tls.md)。C28 的 7 组 Rust 组件用真实 FD 5 轮换不同载荷，实际竞争与取走后重复提交均只发布一次，见 `pgwork/c28/shipment.log` 和 [网络问答](ku-round17-answers-C.md)。

### 冷态首单和独立恢复

`foreign/coldC17.json`、`foreign/coldC17b.json`、`foreign/coldC17c.json` 对应三个独立新副本。同一安装与工作进程字节，同一系统，不清空操作系统缓存。每次满载 4+128 后拒绝额外调用、核对全部 132 个结果。按原订单得到 503 后释放名额、执行冷报价，依据 第二个请求的完成时刻与提交时刻之差 依次为 **1308.733、1375.823、1310.638 ms**。三份总额均 3160，后续另单 1408，未重放结果未知的交易。进程以原脚本信号结束，剩余进程与 PG 会话为零，临时库、目录均清理。

显式检查、同目录二次执行、组件级装载和首次真实交易是四种不同口径。不能把这三次达标归因于实验中未采用的静态绑定，也不能从三次通过推出将来所有冷启动都能守住两秒。

## 最终 D 的独立读回

以 ship17d（CLI 66758767eac8，bundle 87e6197bf100）实际运行。收据 `pgwork/check_network_D.json` 中 D 部分、`D/obsD` 下游事件及 `D/activityD` 记录来自本次 D。并未把 A 的全部行重标为 D。

| D 中重新验证的观测 | Rust | LLVM |
|---|---:|---:|
| 100 个计时器共同等待，ms | 50 | 50 |
| 插入慢请求后 101 个计时器共同等待，ms | 40 | 41 |
| 插入计时器期间健康响应，ms | 0.635 | 0.401 |
| 100 个 Promise 共同等待，ms | 37 | 35 |
| 插入慢请求后 101 个 Promise 共同等待，ms | 36 | 34 |
| 插入 Promise 期间健康响应，ms | 2.283 | 0.583 |
| 两子任务的请求，ms | 59.645 | 52.550 |

两端均验证 128 在途、8 待准入，额外请求 503。独立与 HTTP 等订单合计 12/12。PG 槽数 2、7 的第九请求分别用 285.250、290.125 微秒，均在放行前完成。两次取消在库端确认。PG 专项统计 37 挂起和 37 恢复。多子任务不可简单要求这两个事件计数相等。waveD 为 141/74，单 owner 的 mixD 为 504/216。`tools/llvm-server5/wait_turn.inc` 一个就绪事件可摘除同属一帧的多个登记。两组实际处理 40/40、96/96，最后停放均归零。

`D/instrument.log` 28 格与 `D/frames.jsonl` 40 格检查帧、分配和释放。另用独立库测试二进制执行原百万需求用例，1.976 s 内 15 个提交者提交 100 万次，受限接收且完成 1024，拒绝 998976，队列及内部拒绝均为零。此项衡量限额与回收，不能解读成百万同时执行。

C22 在 D 复现 504。带装载跟踪的三次首单分别是 1793.502、1909.564、2004.523 ms，第三次失败。关闭跟踪的独立副本也失败。每次都按原上限归还 4+128 个在途操作。既有冷态判定照旧，详细时间线见[订单](ku-round17-order.md)。D 的 C35 原始混合业务和 C36 准备后协议两端均通过。

### C28 同轮竞争的范围

服务观察器（`tools/ku-round17/http_turn.py`）先按原服务生成独立程序，确认重编服务对象及重链镜像一致，再在临时副本记录真实 Darwin 事件。保持 120 ms 读截止。为了使三个事件同轮竞争，登记完成后让观察副本的 owner 停留 145 ms，同时对端发出 1 字节，客户端复位。未更改用户工具链，也未用该程序测量性能。

`tcpwork/turn4/result.json` 及 `turn5/result.json` 分别捕获第 12、11 个轮次，EVFILT_READ 数据长度为 1，操作代次 2。分派检查时已过截止 27、26 ms，取消标志仍为 0，截止获胜。同轮检测到客户 FD 10 的 POLLHUP，发出取消。下轮再取消也没有重复转移、释放帧或退休。健康、排空均正常，退出码 0，等待及运行计数归零。turn5 直接运行提交后的脚本。turn1/2 是观察器调试失败，未计成功样本。自然时序发生概率没有测量。Rust 使用不同的 HTTP 和 Task 轮询器，同轮条件在实际做出决定的 Task 上检查。

Rust 整服务观察器（`tools/ku-round17/rust_turn.py`）以 D 的解释器运行相同的 gated 路由，在本机回环加入统计路由。原始程序摘要取自 turn5，保留 160 连接、128 活动、8 排队和 120 ms 读截止。仅在测试子进程的第一次出站读轮询前停留 145 ms，不改内核返回值。run1 为初测，加入 POLLHUP 核对后的收据是 `pgwork/rustturn/run2/result.json`，各自的 `events.log` 和 `observed.json` 由独立复读工具（`tools/ku-round17/readback17.py`）交叉核对。

| 条件 | 轮次 | 进入真实轮询前经过 | 内核返回 | 实际结果 |
|---|---:|---:|---|---|
| 客户端断开、已超时、可读 | 21 | 149539 µs | 唤醒与 TCP 各一字节 | 取消和完成各加一 |
| 无断开、已超时、可读 | 20 | 145562 µs | 仅 TCP | HTTP 500，Task 超时计数未增加 |
| 无断开、截止前正常读 | 19 | 15 µs | 仅 TCP | HTTP 200，返回 probe |

在取消组，HTTP 线程于观察点后 181 µs 取得客户 FD 4 的 17（含 POLLHUP）。连接析构（`src/runtime/interpreter/http_io.rs:2031`）记录取消，PendingHttpTask（`src/runtime/interpreter.rs:197`）请求取消并唤醒 Task select（`src/runtime/task/local_driver/events.rs:169`）。唤醒 FD 10 和出站 FD 7 由另一线程在同一次 poll 取得。原始客户 FD 由 HTTP 线程单独管理。三组健康检查、不同键 fresh 及排空通过，后续没有第二次取消。结束时活动、登记、排队、阻塞和等待边均归零，进程退出码均为 0。此处只验证受控竞争与回收，不取延迟性能成绩。
