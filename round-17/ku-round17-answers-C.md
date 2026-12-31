# 第十七轮网络问答 41–52

本机 macOS ARM64。收据根目录 `target/r17/`，A 为安装候选 ship17a（CLI `69aa2be0bb87`），B 为中途候选 ship17b（CLI `75e9e60a53bf`，源码 `16ef43eeb299`），C 为中途产品候选 ship17c（CLI `d74ca16741a3`，源码 `d9d7c77b300b`，SDK bundle `825b7e15adea`）。离线复核工具（`tools/ku-round17/check_network.py`）读取各轮原始收据，复算结果见 `pgwork/check_network.json`。

### Q41

**同一服务中的 Timer 为什么会影响 TCP？**

needed（`src/backend/llvm/owned/suspend.rs:182`）先判定整个服务是否需要挂起支持。仅有普通 Stream 时可选择专门的事件驱动入口，加入独立的 Timer 路由就使模块需要协程支持，TCP 本身也属于可能等待的操作，因而同一段处理代码的生成与恢复路径可能变化。影响来自构建期分类，不能由此推断每个 TCP 请求都执行了 Timer。已保留原 Timer 路由和等待预算。

### Q42

**能否按路由自动选择？**

已能区分立即执行与可挂起。编译时 Call::awaits（`src/backend/llvm/owned/suspend.rs:92`）沿调用图保守传播，k_route_run（`tools/llvm-server5/wait_route.inc:23`）按处理函数身份分派。A 的 `tcpwork/shipmentA/17/candidate/auto/.ku/build/release/llvm/*/run.ll` 中只有 kf5、kf6、kf7 标为 presplitcoroutine，分别对应一组可等待路由，/ok 使用 k_immediate。尚不能在含 Timer 的同一模块内让所有纯 TCP 路由都保持单独编译时的专门路径。

### Q43

**是否保持 100 个真实并发等待？**

C 的 `C/obsD/` 中，按 Rust / LLVM 顺序，100 个 50 ms Timer 的公共重叠区间为 50 / 49 ms。观察组确认 100 个活动任务后再加一个，101 个 Timer 共同重叠 40 / 39 ms。Node 逐个核对 202 条 armed 和 done 事件。注入前 100 个 Promise 共同重叠 36 / 38 ms，加入后的 101 个共同重叠 35 / 37 ms。任务计数与请求数量分开，重叠按最后开始到最早结束计算。

### Q44

**慢请求期间的实际延迟？**

C 的 `timer-sync`、`timer`、`timer-obs`、`node` 四组健康请求均在首批 100 个慢操作全部开始后发出，在第一个结束前收到 200 和 ready。按 Rust / LLVM 顺序，分别耗时 0.772 / 0.419、2.032 / 0.572、0.852 / 0.524、2.338 / 0.800 ms。`pair-obs` 两子任务的结果为 11 和 21，整波耗时 53.032 / 51.546 ms。[并发验收 C04–C11](ku-round17-concurrency.md) 另列明文 TCP 屏障时第九个请求结果。这些是单次插入观测，不代表持续负载下的 p99。

### Q45

**DNS 请求是否合并？**

按入口区分。Rust Resolver::enqueue（`src/stdlib/http_client_engine.rs:275`）在同一解析器内按完整 host:service 字符串合并进行中的请求。首次解析才建立两名工作线程，队列容量 64，总等候者上限 66，合并加入者也计数。Darwin k_lookup_name（`tools/llvm-server5/dns.inc:64`）在本组件按相同主机和端口合并，最多两组，单组一个工作引用和最多 64 个调用引用。两条路径都不保留已完成结果。LLVM 独立 Task 固定驱动（`src/backend/c_task_reactor.c:17`）的 ku_task_net_resolve 仍直接调用 getaddrinfo，不能算跨入口全覆盖。

### Q46

**单个 DNS 调用取消是否影响其他调用？**

两个合并实现都不把首位调用者的截止时间套给全组。Rust Connector::start（`src/runtime/interpreter/network/connect.rs:17`）只把弱引用交给回调，放弃等待后旧结果无法投递到新连接。answer（`src/stdlib/http_client_engine.rs:299`）在取出组后逐个检查截止时间，丢弃等候者不会立即释放仍在解析的实体名额。Darwin 各自等待并释放自己的引用，底层解析完成后才摘掉活动表项。`dns1` 中 2 项测试覆盖截止分离、66 个等候者和入队失败。`dns-native.log` 与 dns.c（`tools/ku-round17/dns.c`）证实 3 个来访者共享 1 次系统调用、1 个独立超时、另 2 个成功，完成后再次请求会新查。这里验证的是超时隔离，未直接观测所有入口的外部主动取消。

### Q47

**TLS 能否真正挂起？**

可挂起范围为 Rust 异步网络、LLVM 独立 Task 和经挂起转换的 LLVM HTTP 路由。[TLS 记录](ku-round17-tls.md) 列明共用 rustls 步进、方向登记和取消交接点。B 的 `pgwork/tls-shipB.jsonl` 共 31/31，两组原生 HTTP 都实际观测到握手、读等待 parked=1，阻塞计数为 0。独立任务重放 532,000 字节，三入口收到完全一致的明文。普通同步调用依旧等待返回，路由向外部建 TLS 也不等于入站 HTTPS。

### Q48

**纯 TCP 是否新增开销？**

未见新增动态库和会话常驻，不能承诺零指令差异。plain_tcp.py（`tools/ku-round17/plain_tcp.py`）生成的 `pgwork/plain_tcp-shipB.jsonl` 核对 Release 程序，纯明文样例均只动态链接 libSystem，未找到 rustls 或 secure FFI 符号。同步 89,008→89,168 字节，独立异步 178,800→179,024 字节。适配器增加安全通道类型分支，握手才分配扩展所有者，job 复用地址索引槽位。体积差包含同期其他修改，不能单独归因于 TLS。

### Q49

**内置 HTTP 是否能够安全移交连接？**

部分支持。B 与 C 的 Rust 解释器均支持 无路由、独占、单次监听（`tools/ku-round17/upgrade.ku`）。调用 `app.bind` 后由 `listener.accept_upgrade` 消费监听器，内置 HTTP 校验请求并写出 101，原第三方 wire 包继续读写独占明文连接。此入口不能接管现有 reactor 路由，不能交接 TLS 会话。普通响应仍过滤 Upgrade；原生 ku_http_connection_next_request（`src/backend/c_http_runtime.c:2692`）仍关闭或复用原连接。

`B/upgrade.log` 和 `C/upgrade.log` 均由 移交验证工具 在回环实测（测试代码（`tools/ku-round17/upgrade.py`））。同读和分片两个场景得到 101 及协议回应 `02 2a 81 01 01`。路径错误、协议不匹配、要求关闭、重复头、有正文、缺 Host 六个场景均返回 400。等待超时未发响应，101 后对端关闭得到 end_of_stream。10 个场景结束都检查监听端口已关闭。再次操作旧监听器由 E0901 拒绝。显式 LLVM 构建仍在 bind 阶段以 interpreter-only 拒绝，不能计入原生支持。候选 C 的提示还提及旧 C 后端。D 在 src/ir/mod.rs 修正提示，D/upgrade.log 已核对提示明确建议原生路由使用 app.listen，专用监听器使用 ku run。

### Q50

**预读、截止和取消如何交接？**

http_upgrade 与 accept（`src/runtime/interpreter/http_io/upgrade.rs:27`）在握手前取走监听租约，接收后关闭监听器。调用期限与 HTTP 头部及写入期限取较早值，阻塞前后检查终止。部分写保留未写字节，完整发出 101 且检查通过后才移动流和 carry。原操作退出前失败则依持有者析构。`B/upgrade.log` 和 `C/upgrade.log` 中请求头和协议帧前三字节同发时返回的 prefix 长度为 3，逐字节发头部并等 101 再发帧时为 0。协议库先消费前缀，再按需读流，两次得到同一响应。

交接后 adopt_stream（`src/runtime/interpreter/network.rs:32`）把该流移入 独立网络句柄（`src/runtime/interpreter/network/endpoints.rs:32`），读和写各自使用传入时长作为新操作的超时，后续由句柄使用方负责操作、取消与关闭。这里没有正在执行的普通 HTTP handler 或活跃旧事件登记需要跨线程撤销。未证明握手中外部取消与最后一段写同轮竞争时的所有交错。

### Q51

**公共 API 能否支撑第三方协议？**

能覆盖已测二进制帧、连续请求和独立握手。A、B、C 的 `protocol/checkD.json`、`protocol/upgradeD.json`（后两组分别加 `B/`、`C/` 前缀）均 PASS，检查本地依赖安装、离线构建和 Rust、LLVM 的客户端与服务端四种配对。原协议包（`tools/ku-round16/protocol/upgrade/src/main.ku`）自己解析握手，独立对端测试各保留 3 个预读字节。这个例子从开始就由用户代码持有连接，不能代替内置服务接管证据。

### Q52

**哪些需求仍需要核心支持？**

用户代码可改变帧格式与应用协议。要让 LLVM 独立 Task 直接执行监听、accept、shutdown_write 或 UDP 收发，现有 网络操作表（`src/stdlib/net_ops.rs:140`）的独立任务绑定仍为空，还需补类型流转、驱动登记和释放验证。移动带活动读写的连接、从普通 HTTP reactor 导出会话等能力还需运行时所有权支持。DNS 合并策略则可以在现有驱动内部继续完善，不要求用户新增语法。

## C28 附证 · Rust 同一轮网络仲裁

隔离验证（`tools/ku-round17/rust_collision.py`）从源码装配 select（`src/runtime/task/local_driver/events.rs:103`）、netpoll（`src/runtime/interpreter/netpoll.rs:49`）、TCP 所有权移交和归还（`src/runtime/interpreter/network/park.rs:108`）、终止检查（`src/runtime/interpreter/cancellation.rs:257`）和 Task 最终提交（`src/runtime/task.rs:2547`）。测试调用 `rustc` 和本机已缓存、与之匹配的 libc rlib。八个输入文件逐个与 B（`16ef43eeb299`）和 C（`d9d7c77b300b`）对照，源码散列均相同。两套安装的 18 项固定对象也相同。见 `target/r17/pgwork/c28/{shipment.log,bc-inputs.json}`。

屏障（`tools/ku-round17/rust_collision/observe.rs`）在条件初查后、内核等待前启动对端。先写完不保证本机收端此时已可读。初版遇到只收到控制事件，未计通过。最终用有界、非消费的 `peek` 证明先到的描述符已有数据且另一方尚无，再放行第二方。保留 120 ms 读预算和单调时钟，在同一个 `select` 内只执行一次实际 `netpoll::wait`，原样返回事件给选择器。

| 同一调度轮的输入 | poll 返回 | 交付 |
|---|---|---|
| 仅读就绪 | TCP | 读到 A |
| 截止前已取消，有数据 | 唤醒与 TCP | 取消 |
| 已到读截止，有数据 | TCP | `read_timeout` |
| 先取消，后可读，已到期 | 唤醒与 TCP | 取消 |
| 先可读，后取消，已到期 | 唤醒与 TCP | 取消 |
| 取到数据事件后，在同次分派前到期且取消 | TCP | 取消 |
| 前次迟到的唤醒与新连接可读 | 唤醒与 TCP | 只读到新连接的 G |

七次均复用了 5 号 TCP 描述符，每次更换字节。成功归还 Stream，读超时和取消清空持有槽，订阅归零。每次取走首个结果后再尝试取消和两次完成，均只发布一次。读超时是网络操作的可恢复错误值，区别于 Task 终止。测试替代了外部队列、值包装及整机记账，覆盖一次挂起读取的内核事件、仲裁和最终发布。[随后补测的完整 HTTP 服务](ku-round17-concurrency.md)确认 Rust 入口在控制唤醒和 TCP 同时就绪、读截止已过时只取消一次，服务内的任务与等待计数归零。未测该竞争在自然负载中的频率。
